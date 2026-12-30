//! Image uploads. By default an image is resized to 2048 px on its longest
//! edge and re-encoded, which also drops all its metadata. "Keep full
//! quality" keeps the original pixels and strips the metadata from the file
//! as it is. Either way the GPS position of a phone photo never survives.
//! Files are served only through the app, after a login check.

use super::members::Member;
use super::{App, AppError, Result, forbidden, invalid, posts, random_token, settings};
use crate::db::{returned, ts};
use crate::domain::imagemeta::{self, Format};
use chrono::{DateTime, Utc};
use image::{DynamicImage, ImageDecoder, imageops::FilterType};
use std::io::Cursor;
use std::path::PathBuf;

pub const MAX_EDGE: u32 = 2048;
pub const THUMB_EDGE: u32 = 480;
pub const AVATAR_EDGE: u32 = 256;
pub const JPEG_QUALITY: u8 = 82;
pub const THUMB_QUALITY: u8 = 78;

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Upload {
    pub id: i64,
    pub owner_id: i64,
    pub post_id: Option<i64>,
    pub path: String,
    pub thumb_path: String,
    pub mime: String,
    pub thumb_mime: String,
    pub width: i64,
    pub height: i64,
    pub bytes: i64,
    pub full_quality: bool,
    pub created_at: String,
}

macro_rules! cols {
    () => {
        "id, owner_id, post_id, path, thumb_path, mime, thumb_mime, width, height, bytes, full_quality, created_at"
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Post { full_quality: bool },
    Avatar,
}

/// What gets written to disk for one upload.
#[derive(Debug)]
pub struct Processed {
    pub full: Vec<u8>,
    pub full_format: Format,
    /// None: the full image is small enough to be its own thumbnail.
    pub thumb: Option<(Vec<u8>, Format)>,
    pub width: u32,
    pub height: u32,
}

/// Larger images take more memory to work on than a small server has. Enough
/// for the 64 megapixel cameras of phones.
const MAX_PIXELS: u64 = 65_000_000;

fn decode(bytes: &[u8], fmt: Format) -> Result<DynamicImage, String> {
    let mut reader = image::ImageReader::with_format(
        Cursor::new(bytes),
        match fmt {
            Format::Jpeg => image::ImageFormat::Jpeg,
            Format::Png => image::ImageFormat::Png,
            Format::Webp => image::ImageFormat::WebP,
        },
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(320 * 1024 * 1024);
    reader.limits(limits.clone());
    let bad = |e: image::ImageError| {
        match e {
        image::ImageError::Limits(_) => {
            "That image is too large to process. Make it smaller, or save it as a JPEG, and try again."
                .to_string()
        }
        _ => "That image file couldn't be read. It may be damaged.".to_string(),
    }
    };
    let mut decoder = reader.into_decoder().map_err(bad)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err("That image has too many pixels. The most is 65 megapixels.".to_string());
    }
    // `into_decoder` doesn't count the image itself against the limit.
    limits.reserve(decoder.total_bytes()).map_err(bad)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(bad)?;
    img.apply_orientation(orientation);
    Ok(img)
}

fn has_transparency(img: &DynamicImage) -> bool {
    if !img.color().has_alpha() {
        return false;
    }
    match img {
        DynamicImage::ImageRgba8(b) => b.pixels().any(|p| p[3] < 255),
        DynamicImage::ImageLumaA8(b) => b.pixels().any(|p| p[1] < 255),
        other => other.to_rgba8().pixels().any(|p| p[3] < 255),
    }
}

/// JPEG for photos; lossless WebP when there's transparency to keep.
fn encode(img: &DynamicImage, quality: u8) -> Result<(Vec<u8>, Format), String> {
    let mut buf = Vec::new();
    let fail = |e: image::ImageError| format!("Couldn't encode the image: {e}");
    if has_transparency(img) {
        let rgba = img.to_rgba8();
        image::codecs::webp::WebPEncoder::new_lossless(&mut buf)
            .encode(
                &rgba,
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(fail)?;
        Ok((buf, Format::Webp))
    } else {
        let rgb = img.to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality)
            .encode_image(&rgb)
            .map_err(fail)?;
        Ok((buf, Format::Jpeg))
    }
}

fn fit(img: &DynamicImage, edge: u32) -> DynamicImage {
    if img.width() <= edge && img.height() <= edge {
        img.clone()
    } else {
        img.resize(edge, edge, FilterType::CatmullRom)
    }
}

/// Decodes, resizes and re-encodes (or strips) an image. CPU- and
/// memory-heavy: call it off the async threads, one at a time.
pub fn process(bytes: &[u8], kind: Kind) -> Result<Processed, String> {
    let Some(fmt) = imagemeta::sniff(bytes) else {
        return Err(if imagemeta::is_heic(bytes) {
            "HEIC photos can't be read here. On an iPhone, pick the photo from the photo library (it is converted to JPEG on the way), or set Camera → Formats → Most Compatible.".into()
        } else {
            "Only JPEG, PNG and WebP images can be uploaded.".into()
        });
    };
    let img = decode(bytes, fmt)?;
    match kind {
        Kind::Avatar => {
            let side = img.width().min(img.height());
            let square = img.crop_imm(
                (img.width() - side) / 2,
                (img.height() - side) / 2,
                side,
                side,
            );
            let small = fit(&square, AVATAR_EDGE);
            let (full, full_format) = encode(&small, JPEG_QUALITY)?;
            Ok(Processed {
                full,
                full_format,
                thumb: None,
                width: small.width(),
                height: small.height(),
            })
        }
        Kind::Post { full_quality } => {
            let (full, full_format, shown) = if full_quality {
                let stripped = imagemeta::strip(bytes).map_err(|e| e.to_string())?;
                (stripped, fmt, img)
            } else {
                let shown = fit(&img, MAX_EDGE);
                drop(img);
                let (b, f) = encode(&shown, JPEG_QUALITY)?;
                (b, f, shown)
            };
            let thumb =
                if shown.width() <= THUMB_EDGE && shown.height() <= THUMB_EDGE && !full_quality {
                    None
                } else {
                    Some(encode(
                        &shown.thumbnail(THUMB_EDGE, THUMB_EDGE),
                        THUMB_QUALITY,
                    )?)
                };
            Ok(Processed {
                full,
                full_format,
                thumb,
                width: shown.width(),
                height: shown.height(),
            })
        }
    }
}

pub async fn get(app: &App, id: i64) -> Result<Upload> {
    sqlx::query_as(concat!("SELECT ", cols!(), " FROM uploads WHERE id = ?"))
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .ok_or(AppError::NotFound)
}

pub async fn storage_used(app: &App, member_id: Option<i64>) -> Result<i64> {
    Ok(match member_id {
        Some(id) => {
            sqlx::query_scalar("SELECT COALESCE(SUM(bytes), 0) FROM uploads WHERE owner_id = ?")
                .bind(id)
                .fetch_one(&app.db)
                .await?
        }
        None => {
            sqlx::query_scalar("SELECT COALESCE(SUM(bytes), 0) FROM uploads")
                .fetch_one(&app.db)
                .await?
        }
    })
}

fn abs(app: &App, rel: &str) -> PathBuf {
    app.cfg.uploads_dir().join(rel)
}

async fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().expect("upload path has a parent");
    tokio::fs::create_dir_all(dir).await?;
    let tmp = dir.join(format!(".{}.tmp", random_token()));
    let written = match tokio::fs::write(&tmp, bytes).await {
        Ok(()) => tokio::fs::rename(&tmp, path).await,
        Err(e) => Err(e),
    };
    if written.is_err() {
        // Half a file on a full disk is in the way of everything else.
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    Ok(written?)
}

/// Stores an image for a post of the member's own (or, with `post_id` None
/// and `Kind::Avatar`, as an avatar to be set by the caller).
pub async fn store(
    app: &App,
    me: &Member,
    post_id: Option<i64>,
    bytes: impl AsRef<[u8]> + Send + 'static,
    kind: Kind,
    now: DateTime<Utc>,
) -> Result<Upload> {
    if let Some(pid) = post_id {
        let p = posts::get_post(app, pid).await?;
        if p.author_id != me.id {
            return forbidden("You can only add images to your own posts.");
        }
        if p.status == "deleted" {
            return invalid("That post was deleted.");
        }
    }
    let s = settings::load(app).await?;
    let limit_mb = match kind {
        Kind::Post { full_quality: true } => s.max_full_quality_mb,
        _ => s.max_upload_mb,
    };
    if bytes.as_ref().len() as i64 > limit_mb * 1024 * 1024 {
        return invalid(format!("That file is over the {limit_mb} MB limit."));
    }
    let processed = {
        let permits = app.image_permits.clone();
        let permit = permits.acquire_owned().await.map_err(anyhow::Error::from)?;
        // The permit goes along: the work goes on after its sender has left,
        // and the next image must wait for it all the same.
        let work = move || (process(bytes.as_ref(), kind), permit).0;
        tokio::task::spawn_blocking(work)
            .await
            .map_err(anyhow::Error::from)?
            .map_err(AppError::Invalid)?
    };
    let total = processed.full.len() + processed.thumb.as_ref().map_or(0, |t| t.0.len());
    if s.storage_quota_mb > 0 && !matches!(kind, Kind::Avatar) {
        let used = storage_used(app, Some(me.id)).await?;
        if used + total as i64 > s.storage_quota_mb * 1024 * 1024 {
            return invalid(format!(
                "That would take you over your {} MB of image storage. Delete an old image post, or ask an admin.",
                s.storage_quota_mb
            ));
        }
    }
    let stem = format!("{}/{}", now.format("%Y-%m"), &random_token()[..24]);
    let path = format!("{stem}.{}", processed.full_format.ext());
    let (thumb_path, thumb_mime) = match &processed.thumb {
        Some((_, f)) => (format!("{stem}.thumb.{}", f.ext()), f.mime()),
        None => (path.clone(), processed.full_format.mime()),
    };
    let row = sqlx::query_scalar::<_, i64>(
        // Not the number SQLite would choose: that can be a deleted image's.
        "INSERT INTO uploads (id, owner_id, post_id, path, thumb_path, mime, thumb_mime, width, height, bytes, full_quality, created_at)
         VALUES ((SELECT value + 1 FROM counters WHERE name = 'uploads'), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(me.id)
    .bind(post_id)
    .bind(&path)
    .bind(&thumb_path)
    .bind(processed.full_format.mime())
    .bind(thumb_mime)
    .bind(i64::from(processed.width))
    .bind(i64::from(processed.height))
    .bind(total as i64)
    .bind(matches!(kind, Kind::Post { full_quality: true }))
    .bind(ts(now));
    let stored: Result<i64> = async {
        write_atomic(&abs(app, &path), &processed.full).await?;
        if let Some((bytes, _)) = &processed.thumb {
            write_atomic(&abs(app, &thumb_path), bytes).await?;
        }
        Ok(row.fetch_all(&app.db).await.and_then(returned)?)
    }
    .await;
    match stored {
        Ok(id) => get(app, id).await,
        Err(e) => {
            remove_file(app, &path).await;
            remove_file(app, &thumb_path).await;
            Err(match e {
                AppError::Db(sqlx::Error::Database(d)) if d.is_foreign_key_violation() => {
                    AppError::Invalid("That post was deleted.".into())
                }
                e => e,
            })
        }
    }
}

/// Whether a member may see an upload: their own, one in a delivered post,
/// or anyone's avatar.
pub async fn can_view(app: &App, me: &Member, u: &Upload) -> Result<bool> {
    if u.owner_id == me.id {
        return Ok(true);
    }
    shown_to_all(app, u).await
}

/// Whether a delivered post shows the image, or a member has it as their
/// picture. A post's unsaved or removed images are nobody else's to see, and
/// their numbers are easy to guess.
async fn shown_to_all(app: &App, u: &Upload) -> Result<bool> {
    let picture: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members WHERE avatar_upload_id = ?)")
            .bind(u.id)
            .fetch_one(&app.db)
            .await?;
    if picture {
        return Ok(true);
    }
    // Its own post first, since that is quick to find.
    let body: Option<String> =
        sqlx::query_scalar("SELECT body_md FROM posts WHERE id = ? AND status = 'delivered'")
            .bind(u.post_id)
            .fetch_optional(&app.db)
            .await?;
    if body.is_some_and(|b| crate::domain::markdown::referenced_uploads(&b).contains(&u.id)) {
        return Ok(true);
    }
    let others = also_shown_in(app, u).await?;
    Ok(others.first().is_some_and(|(_, s)| s == "delivered"))
}

/// The owner's other posts that show the image, delivered ones first. Text is
/// moved between posts, and its images are still the ones that were added to
/// the first post.
async fn also_shown_in(app: &App, u: &Upload) -> Result<Vec<(i64, String)>> {
    let posts: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, status, body_md FROM posts
         WHERE author_id = ? AND id != COALESCE(?, 0) AND status != 'deleted' AND instr(body_md, ?) > 0
         ORDER BY status = 'delivered' DESC, id DESC",
    )
    .bind(u.owner_id)
    .bind(u.post_id)
    .bind(format!("/uploads/{}", u.id))
    .fetch_all(&app.db)
    .await?;
    Ok(posts
        .into_iter()
        .filter(|(_, _, body)| crate::domain::markdown::referenced_uploads(body).contains(&u.id))
        .map(|(id, status, _)| (id, status))
        .collect())
}

/// Gives the image to another post that shows it, if there is one, because
/// its own post is going away or no longer shows it.
async fn hand_over(app: &App, u: &Upload) -> Result<bool> {
    let posts = also_shown_in(app, u).await?;
    let Some((post_id, _)) = posts.first() else {
        return Ok(false);
    };
    sqlx::query("UPDATE uploads SET post_id = ? WHERE id = ?")
        .bind(post_id)
        .bind(u.id)
        .execute(&app.db)
        .await?;
    Ok(true)
}

/// The images that go when this post does. Those that another post by their
/// owner shows are handed over to it.
pub async fn only_in(app: &App, post_id: i64) -> Result<Vec<Upload>> {
    let mut going = Vec::new();
    for u in of_posts(app, &[post_id]).await? {
        if !hand_over(app, &u).await? {
            going.push(u);
        }
    }
    Ok(going)
}

/// The file to send, open, with its length and type. It is read as it is
/// sent: an original can be large, and a slow reader takes minutes.
pub async fn open(app: &App, u: &Upload, thumb: bool) -> Result<(tokio::fs::File, u64, String)> {
    let (rel, mime) = if thumb {
        (&u.thumb_path, &u.thumb_mime)
    } else {
        (&u.path, &u.mime)
    };
    let missing = |e: std::io::Error| {
        tracing::error!("upload {} is missing on disk: {e}", u.id);
        AppError::NotFound
    };
    let file = tokio::fs::File::open(abs(app, rel))
        .await
        .map_err(missing)?;
    let len = file.metadata().await.map_err(missing)?.len();
    Ok((file, len, mime.clone()))
}

async fn remove_file(app: &App, rel: &str) {
    if let Err(e) = tokio::fs::remove_file(abs(app, rel)).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("couldn't delete {rel}: {e}");
    }
}

async fn remove_files(app: &App, u: &Upload) {
    remove_file(app, &u.path).await;
    remove_file(app, &u.thumb_path).await;
}

pub async fn delete(app: &App, id: i64) -> Result<()> {
    if let Ok(u) = get(app, id).await {
        sqlx::query("UPDATE members SET avatar_upload_id = NULL WHERE avatar_upload_id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
        sqlx::query("DELETE FROM uploads WHERE id = ?")
            .bind(id)
            .execute(&app.db)
            .await?;
        remove_files(app, &u).await;
    }
    Ok(())
}

/// Deletes the images that an edit took out of a post, unless another post
/// by their owner shows them.
pub async fn taken_out(app: &App, post_id: i64, before: &str, after: &str) -> Result<()> {
    use crate::domain::markdown::referenced_uploads;
    let left = referenced_uploads(after);
    for id in referenced_uploads(before) {
        if !left.contains(&id)
            && let Ok(u) = get(app, id).await
            && u.post_id == Some(post_id)
            && !hand_over(app, &u).await?
        {
            delete(app, id).await?;
        }
    }
    Ok(())
}

/// Deletes images that their post doesn't show, except in drafts. One added
/// in the last day is left alone: the text it is meant for may still be open
/// on somebody's page. Until then `can_view` hides it. The same goes for
/// images of no post that are nobody's picture.
pub async fn prune(app: &App) -> Result<usize> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT u.id, COALESCE(p.body_md, '') FROM uploads u LEFT JOIN posts p ON p.id = u.post_id
         WHERE u.created_at < ? AND CASE WHEN p.id IS NULL
           THEN NOT EXISTS (SELECT 1 FROM members WHERE avatar_upload_id = u.id)
           ELSE p.status IN ('waiting', 'delivered', 'deleted') END",
    )
    .bind(ts(app.now() - chrono::Duration::days(1)))
    .fetch_all(&app.db)
    .await?;
    let mut n = 0;
    for (upload_id, body) in rows {
        if !crate::domain::markdown::referenced_uploads(&body).contains(&upload_id)
            && !hand_over(app, &get(app, upload_id).await?).await?
        {
            delete(app, upload_id).await?;
            n += 1;
        }
    }
    Ok(n)
}

/// Takes the metadata out of the full-quality images stored before
/// `imagemeta` learned to find all of it. Once: the images added since then
/// are clean.
pub async fn clean_stored_once(app: &App) -> Result<()> {
    const KEY: &str = "images_cleaned";
    if settings::get_state(app, KEY).await?.is_some() {
        return Ok(());
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, path FROM uploads WHERE full_quality = 1 ORDER BY id")
            .fetch_all(&app.db)
            .await?;
    let mut cleaned = 0;
    for (id, path) in rows {
        let path = abs(app, &path);
        let Ok(before) = tokio::fs::read(&path).await else {
            continue; // deleted meanwhile, or missing already
        };
        let size = before.len() as i64;
        let after = tokio::task::spawn_blocking(move || {
            let after = imagemeta::strip(&before);
            after.map(|a| (a != before).then_some(a))
        });
        match after.await.map_err(anyhow::Error::from)? {
            Ok(None) => {}
            Ok(Some(after)) => {
                write_atomic(&path, &after).await?;
                sqlx::query("UPDATE uploads SET bytes = bytes + ? WHERE id = ?")
                    .bind(after.len() as i64 - size)
                    .bind(id)
                    .execute(&app.db)
                    .await?;
                cleaned += 1;
            }
            Err(e) => tracing::warn!("upload {id} couldn't be cleaned of metadata: {e}"),
        }
    }
    if cleaned > 0 {
        tracing::info!("took the remaining metadata out of {cleaned} stored image(s)");
    }
    settings::set_state(app, KEY, "1").await?;
    Ok(())
}

/// `prune`, once a day.
pub async fn prune_if_due(app: &App, now: DateTime<Utc>) -> Result<usize> {
    const KEY: &str = "images_pruned";
    let last = settings::get_state(app, KEY).await?;
    if last.is_some_and(|l| crate::db::parse_ts(&l) + chrono::Duration::days(1) > now) {
        return Ok(0);
    }
    let n = prune(app).await?;
    settings::set_state(app, KEY, &ts(now)).await?;
    Ok(n)
}

/// The uploads of these posts, read before a transaction that deletes them
/// with `delete_rows`.
pub async fn of_posts(app: &App, post_ids: &[i64]) -> Result<Vec<Upload>> {
    let mut out = Vec::new();
    for id in post_ids {
        let mut ups: Vec<Upload> = sqlx::query_as(concat!(
            "SELECT ",
            cols!(),
            " FROM uploads WHERE post_id = ? ORDER BY id"
        ))
        .bind(id)
        .fetch_all(&app.db)
        .await?;
        out.append(&mut ups);
    }
    Ok(out)
}

/// Deletes these uploads' rows on the caller's transaction. Their files stay
/// until `remove_all_files`, called after the commit: a rolled-back
/// transaction must not leave posts pointing at missing images.
pub async fn delete_rows(conn: &mut sqlx::SqliteConnection, ups: &[Upload]) -> Result<()> {
    for u in ups {
        sqlx::query("UPDATE members SET avatar_upload_id = NULL WHERE avatar_upload_id = ?")
            .bind(u.id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM uploads WHERE id = ?")
            .bind(u.id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// The files of uploads whose rows `delete_rows` removed and committed.
pub async fn remove_all_files(app: &App, ups: &[Upload]) {
    for u in ups {
        remove_files(app, u).await;
    }
}

pub async fn owned_by(app: &App, member_id: i64) -> Result<Vec<Upload>> {
    Ok(sqlx::query_as(concat!(
        "SELECT ",
        cols!(),
        " FROM uploads WHERE owner_id = ? ORDER BY id"
    ))
    .bind(member_id)
    .fetch_all(&app.db)
    .await?)
}

/// Uploads anyone signed in can see: in delivered posts, and avatars.
pub async fn visible_to_all(app: &App) -> Result<Vec<Upload>> {
    let all: Vec<Upload> = sqlx::query_as(concat!("SELECT ", cols!(), " FROM uploads ORDER BY id"))
        .fetch_all(&app.db)
        .await?;
    let mut seen = Vec::new();
    for u in all {
        if shown_to_all(app, &u).await? {
            seen.push(u);
        }
    }
    Ok(seen)
}

/// Where an upload's file lives on disk.
pub fn file_path(app: &App, rel: &str) -> PathBuf {
    abs(app, rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    /// The size is in the header, so nothing is decoded to find out.
    #[test]
    fn huge_images_are_refused_by_their_size() {
        let mut b = jpeg(64, 64);
        let sof = b.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        let mut sized = |w: u16, h: u16| {
            b[sof + 5..sof + 7].copy_from_slice(&h.to_be_bytes());
            b[sof + 7..sof + 9].copy_from_slice(&w.to_be_bytes());
            decode(&b, Format::Jpeg)
        };
        assert!(sized(64, 64).is_ok());
        for (w, h) in [(10_000, 10_000), (16_000, 12_000), (9_000, 7_300)] {
            let e = sized(w, h).unwrap_err();
            assert!(e.contains("too many pixels"), "{w}x{h}: {e}");
        }
        // A long panorama has few pixels, so it's told something else.
        let e = sized(20_000, 100).unwrap_err();
        assert!(e.contains("Make it smaller"), "{e}");
    }

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
        let mut b = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 90)
            .encode_image(&img)
            .unwrap();
        b
    }

    fn png_rgba(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let img = RgbaImage::from_pixel(w, h, Rgba([10, 20, 30, alpha]));
        let mut b = Vec::new();
        img.write_to(&mut Cursor::new(&mut b), image::ImageFormat::Png)
            .unwrap();
        b
    }

    /// Puts an EXIF block with GPS-ish text and an orientation into a JPEG.
    fn with_exif(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let mut t = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        t.extend_from_slice(&orientation.to_be_bytes());
        t.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        t.extend_from_slice(b"GPS 60.17N 24.94E");
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend(t);
        let mut out = jpeg[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend(payload);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn contains(h: &[u8], n: &[u8]) -> bool {
        h.windows(n.len()).any(|w| w == n)
    }

    #[test]
    fn large_photo_is_resized_and_stripped() {
        let src = with_exif(&jpeg(3000, 1000), 1);
        assert!(contains(&src, b"GPS"));
        let p = process(
            &src,
            Kind::Post {
                full_quality: false,
            },
        )
        .unwrap();
        assert_eq!((p.width, p.height), (2048, 683));
        assert_eq!(p.full_format, Format::Jpeg);
        assert!(!contains(&p.full, b"GPS"));
        let (thumb, tf) = p.thumb.unwrap();
        assert_eq!(tf, Format::Jpeg);
        let t = image::load_from_memory(&thumb).unwrap();
        assert_eq!(t.width(), 480);
    }

    #[test]
    fn rotated_photo_comes_out_upright() {
        // Orientation 6: stored landscape, shown portrait.
        let src = with_exif(&jpeg(600, 400), 6);
        let p = process(
            &src,
            Kind::Post {
                full_quality: false,
            },
        )
        .unwrap();
        assert_eq!((p.width, p.height), (400, 600));
        let full = process(&src, Kind::Post { full_quality: true }).unwrap();
        assert_eq!((full.width, full.height), (400, 600));
        assert!(!contains(&full.full, b"GPS"));
        // The minimal EXIF keeps the orientation for viewers of the original.
        let at = full.full.windows(6).position(|w| w == b"Exif\0\0").unwrap();
        assert_eq!(imagemeta::exif_orientation(&full.full[at + 6..]), Some(6));
    }

    #[test]
    fn full_quality_keeps_pixels() {
        let src = jpeg(3000, 2000);
        let p = process(&src, Kind::Post { full_quality: true }).unwrap();
        assert_eq!((p.width, p.height), (3000, 2000));
        assert_eq!(p.full, imagemeta::strip(&src).unwrap());
        assert!(p.thumb.is_some());
    }

    #[test]
    fn small_image_is_its_own_thumbnail() {
        let p = process(
            &jpeg(300, 200),
            Kind::Post {
                full_quality: false,
            },
        )
        .unwrap();
        assert!(p.thumb.is_none());
    }

    #[test]
    fn transparency_decides_the_format() {
        let p = process(
            &png_rgba(100, 100, 128),
            Kind::Post {
                full_quality: false,
            },
        )
        .unwrap();
        assert_eq!(p.full_format, Format::Webp);
        let p = process(
            &png_rgba(100, 100, 255),
            Kind::Post {
                full_quality: false,
            },
        )
        .unwrap();
        assert_eq!(p.full_format, Format::Jpeg);
    }

    #[test]
    fn avatars_are_square() {
        let p = process(&jpeg(900, 500), Kind::Avatar).unwrap();
        assert_eq!((p.width, p.height), (AVATAR_EDGE, AVATAR_EDGE));
        let p = process(&jpeg(100, 60), Kind::Avatar).unwrap();
        assert_eq!((p.width, p.height), (60, 60));
    }

    #[test]
    fn rejects_other_files() {
        assert!(
            process(b"GIF89a....", Kind::Avatar)
                .unwrap_err()
                .contains("JPEG, PNG")
        );
        assert!(
            process(b"\0\0\0\x18ftypheic\0\0\0\0", Kind::Avatar)
                .unwrap_err()
                .contains("HEIC")
        );
        let mut broken = jpeg(50, 50);
        broken.truncate(40);
        assert!(
            process(
                &broken,
                Kind::Post {
                    full_quality: false
                }
            )
            .is_err()
        );
    }
}

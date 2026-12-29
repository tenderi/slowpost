//! Taking your words with you: a zip of Markdown files and images. A member
//! exports what they wrote; an admin exports the whole forum.

use super::members::Member;
use super::uploads;
use super::{App, AppError, Result, forbidden};
use crate::db::parse_ts;
use crate::domain::text;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, sqlx::FromRow)]
struct Row {
    post_id: i64,
    thread_id: i64,
    title: String,
    board_slug: String,
    board_name: String,
    author: String,
    body_md: String,
    status: String,
    delivered_at: Option<String>,
    created_at: String,
}

/// A thread note that belongs in the export.
#[derive(Debug, sqlx::FromRow)]
struct NoteRow {
    thread_id: i64,
    title: String,
    board_slug: String,
    board_name: String,
    note_md: String,
    note_visible: bool,
}

fn note_md(n: &NoteRow) -> String {
    let hidden = if n.note_visible {
        ""
    } else {
        " (visible only to you)"
    };
    let mut md = format!("> **Thread note{hidden}**\n>\n");
    for line in n.note_md.lines() {
        md.push_str(&format!("> {line}\n"));
    }
    md.push('\n');
    md
}

fn thread_file(board_slug: &str, thread_id: i64, title: &str) -> String {
    let slug = text::slugify(title);
    format!(
        "threads/{board_slug}/{thread_id}-{}.md",
        if slug.is_empty() { "thread" } else { &slug }
    )
}

#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    Member(&'a Member),
    Everything,
}

fn ext(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    }
}

/// Builds the zip in the data directory and returns its path. The caller
/// sends it and removes it.
/// Where exports are made. Nothing in it is worth keeping after a restart.
pub fn dir(app: &App) -> PathBuf {
    app.cfg.data_dir.join("tmp")
}

/// A finished export. Its file goes with it, also when the member closed the
/// tab before it was ready and nobody is left to take it.
#[derive(Debug)]
pub struct Zip(PathBuf);

impl AsRef<std::path::Path> for Zip {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Zip {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The text with its images pointing at their files in the export. One pass,
/// however many images there are.
fn link_images(body: &str, names: &BTreeMap<i64, String>) -> String {
    const LINK: &str = "(/uploads/";
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find(LINK) {
        let after = &rest[at + LINK.len()..];
        let id = after.split_once(')').map(|(id, _)| id);
        let name = id.and_then(|id| names.get(&id.parse().ok()?));
        out.push_str(&rest[..at]);
        match (id, name) {
            (Some(id), Some(name)) => {
                out.push_str(&format!("(../../{name})"));
                rest = &after[id.len() + 1..];
            }
            _ => {
                out.push_str(LINK);
                rest = after;
            }
        }
    }
    out + rest
}

pub async fn build(app: &App, me: &Member, scope: Scope<'_>) -> Result<Zip> {
    if matches!(scope, Scope::Everything) && !me.is_admin() {
        return forbidden("Only admins can export the whole forum.");
    }
    const SELECT: &str =
        "SELECT p.id AS post_id, p.thread_id, t.title, b.slug AS board_slug, b.name AS board_name,
                m.display_name AS author, p.body_md, p.status, p.delivered_at, p.created_at
         FROM posts p JOIN threads t ON t.id = p.thread_id JOIN boards b ON b.id = t.board_id
         JOIN members m ON m.id = p.author_id";
    let rows: Vec<Row> = match scope {
        Scope::Member(m) => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{SELECT} WHERE p.author_id = ? AND p.status != 'deleted' ORDER BY t.id, p.id"
            )))
            .bind(m.id)
            .fetch_all(&app.db)
            .await?
        }
        Scope::Everything => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{SELECT} WHERE p.status = 'delivered' ORDER BY t.id, p.seq"
            )))
            .fetch_all(&app.db)
            .await?
        }
    };
    // Thread notes, fetched on their own: a starter whose posts in a thread
    // are all gone still owns its note. A member's own notes, hidden ones
    // included; in the forum export, the visible ones.
    const NOTES: &str =
        "SELECT t.id AS thread_id, t.title, b.slug AS board_slug, b.name AS board_name,
                t.note_md, t.note_visible
         FROM threads t JOIN boards b ON b.id = t.board_id WHERE t.note_md != ''";
    let note_rows: Vec<NoteRow> =
        match scope {
            Scope::Member(m) => {
                sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "{NOTES} AND t.created_by = ? ORDER BY t.id"
                )))
                .bind(m.id)
                .fetch_all(&app.db)
                .await?
            }
            Scope::Everything => sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{NOTES} AND t.note_visible = 1 AND t.last_delivered_at IS NOT NULL ORDER BY t.id"
            )))
            .fetch_all(&app.db)
            .await?,
        };
    let mut notes: BTreeMap<i64, NoteRow> =
        note_rows.into_iter().map(|n| (n.thread_id, n)).collect();
    let ups: Vec<uploads::Upload> = match scope {
        Scope::Member(m) => uploads::owned_by(app, m.id).await?,
        Scope::Everything => uploads::visible_to_all(app).await?,
    };
    let mut images: Vec<(i64, String, PathBuf)> = Vec::new();
    for u in &ups {
        images.push((
            u.id,
            format!("images/{}.{}", u.id, ext(&u.mime)),
            uploads::file_path(app, &u.path),
        ));
    }
    let image_names: BTreeMap<i64, String> =
        images.iter().map(|(id, n, _)| (*id, n.clone())).collect();

    // One Markdown file per thread.
    let tz = app.cfg.tz;
    let mut files: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let t = &rows[i];
        let mut md = format!("# {}\n\nBoard: {}\n\n", t.title, t.board_name);
        if let Some(n) = notes.remove(&t.thread_id) {
            md.push_str(&note_md(&n));
        }
        let mut j = i;
        while j < rows.len() && rows[j].thread_id == t.thread_id {
            let r = &rows[j];
            let when = r
                .delivered_at
                .as_deref()
                .map(parse_ts)
                .unwrap_or_else(|| parse_ts(&r.created_at))
                .with_timezone(&tz)
                .format("%Y-%m-%d %H:%M");
            let state = match r.status.as_str() {
                "draft" => " (draft, never sent)",
                "waiting" => " (waiting for delivery)",
                _ => "",
            };
            let body = link_images(&r.body_md, &image_names);
            md.push_str(&format!(
                "---\n\n**{}**, {when}{state} <a id=\"p{}\"></a>\n\n{}\n\n",
                r.author,
                r.post_id,
                body.trim()
            ));
            j += 1;
        }
        files.push((thread_file(&t.board_slug, t.thread_id, &t.title), md));
        i = j;
    }
    // Notes on threads with none of the member's posts left.
    for n in notes.values() {
        let md = format!("# {}\n\nBoard: {}\n\n{}", n.title, n.board_name, note_md(n));
        files.push((thread_file(&n.board_slug, n.thread_id, &n.title), md));
    }

    let s = super::settings::load(app).await?;
    let now = app.now().with_timezone(&tz).format("%Y-%m-%d %H:%M %Z");
    let mut readme = match scope {
        Scope::Member(m) => format!(
            "Everything {} wrote on {}, exported {now}.\n\nthreads/  one Markdown file per thread you posted in, with your posts\nimages/   the pictures you uploaded\nthemes/   the themes you wrote, if any\nprofile.md\n",
            m.display_name, s.instance_name
        ),
        Scope::Everything => format!(
            "All delivered posts on {}, exported {now}.\n\nthreads/   one Markdown file per thread\nimages/    every uploaded picture\nmembers.csv\nabout.fi.md, about.en.md\n",
            s.instance_name
        ),
    };
    readme.push_str("\nImages are linked relatively, so the Markdown files show them when opened from this folder.\n");
    files.push(("README.txt".into(), readme));
    match scope {
        Scope::Member(m) => {
            files.push((
                "profile.md".into(),
                format!(
                    "# {}\n\nEmail: {}\nJoined: {}\nDigest: {}\n\n{}\n\n## Signature\n\n{}\n",
                    m.display_name,
                    m.email,
                    parse_ts(&m.created_at)
                        .with_timezone(&tz)
                        .format("%Y-%m-%d"),
                    m.digest,
                    m.bio,
                    m.signature
                ),
            ));
            for th in super::themes::own_all(app, m.id).await? {
                files.push((
                    format!("themes/{}.theme", th.id),
                    format!("# {}\n{}", th.name, th.source),
                ));
            }
        }
        Scope::Everything => {
            let mut csv = String::from("id,display_name,email,role,status,invited_by,joined\n");
            for m in super::members::list(app).await? {
                let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
                csv.push_str(&format!(
                    "{},{},{},{},{},{},{}\n",
                    m.id,
                    q(&m.display_name),
                    q(&m.email),
                    m.role,
                    m.status,
                    m.invited_by.map(|i| i.to_string()).unwrap_or_default(),
                    &m.created_at[..10.min(m.created_at.len())]
                ));
            }
            files.push(("members.csv".into(), csv));
            files.push(("about.fi.md".into(), s.about_fi.clone()));
            files.push(("about.en.md".into(), s.about_en.clone()));
        }
    }

    let dir = dir(app);
    let name = format!("export-{}.zip", &super::random_token()[..16]);
    let zip = Zip(dir.join(name));
    let stamp = {
        use chrono::{Datelike, Timelike};
        let l = app.now().with_timezone(&tz);
        zip::DateTime::from_date_and_time(
            l.year().clamp(1980, 2107) as u16,
            l.month() as u8,
            l.day() as u8,
            l.hour() as u8,
            l.minute() as u8,
            l.second() as u8,
        )
        .unwrap_or_default()
    };
    tokio::task::spawn_blocking(move || -> anyhow::Result<Zip> {
        std::fs::create_dir_all(&dir)?;
        let f = std::fs::File::create(&zip)?;
        let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
        let text_opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(stamp);
        // Images are already compressed.
        let img_opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(stamp);
        for (name, body) in files {
            z.start_file(name, text_opts)?;
            z.write_all(body.as_bytes())?;
        }
        for (_, name, src) in images {
            match std::fs::File::open(&src) {
                Ok(mut f) => {
                    z.start_file(name, img_opts)?;
                    std::io::copy(&mut f, &mut z)?;
                }
                Err(e) => tracing::warn!("export skipped {}: {e}", src.display()),
            }
        }
        z.finish()?.flush()?;
        Ok(zip)
    })
    .await
    .map_err(|e| AppError::Other(e.into()))?
    .map_err(AppError::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_point_into_the_export() {
        let names = BTreeMap::from([(1, "images/1.jpg".into()), (12, "images/12.png".into())]);
        for (md, out) in [
            ("a ![](/uploads/1) b", "a ![](../../images/1.jpg) b"),
            (
                "![x](/uploads/12)![](/uploads/1)",
                "![x](../../images/12.png)![](../../images/1.jpg)",
            ),
            // Not in the export, or no image at all.
            ("![](/uploads/2) (/uploads/", "![](/uploads/2) (/uploads/"),
            (
                "(/uploads/1 (/uploads/1)",
                "(/uploads/1 (../../images/1.jpg)",
            ),
            ("(/uploads/ä) ä", "(/uploads/ä) ä"),
        ] {
            assert_eq!(link_images(md, &names), out);
        }
    }
}

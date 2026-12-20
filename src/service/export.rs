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
    note_md: String,
    note_visible: bool,
    started_by: i64,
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
pub async fn build(app: &App, me: &Member, scope: Scope<'_>) -> Result<PathBuf> {
    if matches!(scope, Scope::Everything) && !me.is_admin() {
        return forbidden("Only admins can export the whole forum.");
    }
    const SELECT: &str =
        "SELECT p.id AS post_id, p.thread_id, t.title, b.slug AS board_slug, b.name AS board_name,
                m.display_name AS author, p.body_md, p.status, p.delivered_at, p.created_at,
                t.note_md, t.note_visible, t.created_by AS started_by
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
        // The thread note: a member's own, and everyone's visible ones in the
        // forum export.
        let note_is_theirs = match scope {
            Scope::Member(m) => t.started_by == m.id,
            Scope::Everything => t.note_visible,
        };
        if note_is_theirs && !t.note_md.is_empty() {
            let hidden = if t.note_visible {
                ""
            } else {
                " (visible only to you)"
            };
            md.push_str(&format!("> **Thread note{hidden}**\n>\n"));
            for line in t.note_md.lines() {
                md.push_str(&format!("> {line}\n"));
            }
            md.push('\n');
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
            let mut body = r.body_md.clone();
            for (id, name) in &image_names {
                body = body.replace(&format!("(/uploads/{id})"), &format!("(../../{name})"));
            }
            md.push_str(&format!(
                "---\n\n**{}**, {when}{state} <a id=\"p{}\"></a>\n\n{}\n\n",
                r.author,
                r.post_id,
                body.trim()
            ));
            j += 1;
        }
        let slug = text::slugify(&t.title);
        files.push((
            format!(
                "threads/{}/{}-{}.md",
                t.board_slug,
                t.thread_id,
                if slug.is_empty() { "thread" } else { &slug }
            ),
            md,
        ));
        i = j;
    }

    let s = super::settings::load(app).await?;
    let now = app.now().with_timezone(&tz).format("%Y-%m-%d %H:%M %Z");
    let mut readme = match scope {
        Scope::Member(m) => format!(
            "Everything {} wrote on {}, exported {now}.\n\nthreads/  one Markdown file per thread you posted in, with your posts\nimages/   the pictures you uploaded\nprofile.md\n",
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
                    "# {}\n\nEmail: {}\nJoined: {}\nDigest: {}\n\n{}\n",
                    m.display_name,
                    m.email,
                    parse_ts(&m.created_at)
                        .with_timezone(&tz)
                        .format("%Y-%m-%d"),
                    m.digest,
                    m.bio
                ),
            ));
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

    let dir = app.cfg.data_dir.join("tmp");
    let name = format!("export-{}.zip", &super::random_token()[..16]);
    let path = dir.join(name);
    let out = path.clone();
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
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        std::fs::create_dir_all(&dir)?;
        let f = std::fs::File::create(&out)?;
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
        Ok(())
    })
    .await
    .map_err(|e| AppError::Other(e.into()))?
    .map_err(AppError::Other)?;
    Ok(path)
}

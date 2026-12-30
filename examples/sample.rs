//! A throwaway forum with Finnish sample threads, for trying things out:
//!
//!     cargo run --example sample -- <3|40> <cards|classic> [port]
//!
//! It makes a new temporary database each time, never opens an existing one,
//! and sends no email. The reader starts with 3 or 40 unread threads, the same
//! ones every time.

use anyhow::{Context, bail};
use chrono::{DateTime, Duration, Utc};
use slowpost::config::Config;
use slowpost::service::mail::FakeMailer;
use slowpost::service::members::{self, Member};
use slowpost::service::{App, auth, boards, posts, settings};
use std::sync::Arc;

const BOARDS: [(&str, &str); 6] = [
    ("Kulttuuri", "Kirjat, elokuvat, musiikki ja taide."),
    ("Tapahtumat", "Yhteiset menot ja illanvietot."),
    ("Ruoka ja juoma", "Reseptejä, vinkkejä ja ravintoloita."),
    ("Koti ja puutarha", "Remontit, kasvit ja kalusteet."),
    ("Matkat", "Suunnitelmia ja matkakertomuksia."),
    ("Tekniikka", "Laitteet, ohjelmat ja korjaaminen."),
];

#[rustfmt::skip]
/// (board, title, opening post). The last ones are the unread ones.
const THREADS: [(usize, &str, &str); 46] = [
    (0, "Paras konsertti, jossa olet käynyt", "Oma suosikkini on pieni kellarikeikka vuosien takaa. Entä teidän?"),
    (1, "Lautapelit marraskuussa", "Pelataanko taas porukalla? Meille mahtuu kahdeksan."),
    (2, "Hapanjuuren hoito", "Juureni on ollut viikon jääkaapissa. Miten herätän sen?"),
    (3, "Ikkunoiden tiivistys", "Vanhat ikkunat vetävät. Riittääkö pelkkä tiivistenauha?"),
    (4, "Yöjunalla pohjoiseen", "Onko joku matkustanut makuuvaunussa lasten kanssa?"),
    (5, "Vanhan kannettavan pelastaminen", "Kone on kymmenen vuotta vanha mutta ehjä. Mitä siihen kannattaa asentaa?"),
    (0, "Hyviä kirjoja talveksi", "Kun illat pimenevät, olisi mukava löytää jotain kunnollista luettavaa."),
    (1, "Kesän mökkireissu", "Varataanko sama mökki kuin viimeksi? Heinäkuun toinen viikko olisi vapaana."),
    (2, "Joulupöydän kasvisruoat", "Tänä vuonna pöydässä on neljä kasvissyöjää. Mitä lanttulaatikon rinnalle?"),
    (3, "Huonekasvi, joka kestää pimeän olohuoneen ja unohtelevan kastelijan", "Pohjoisikkuna ja muistamaton hoitaja. Mikä jää henkiin?"),
    (4, "Viikonloppu Tallinnassa", "Lähdemme helmikuussa. Mitä kannattaa nähdä vanhankaupungin ulkopuolella?"),
    (5, "Valokuvien varmuuskopiointi", "Kuvia on kahdessa puhelimessa ja kolmella levyllä. Miten te olette järjestäneet tämän?"),
    (0, "Levyraati", "Jokainen ehdottaa yhtä levyä, ja kuunnellaan ne ennen kuun loppua."),
    (1, "Elokuvailta", "Seuraava elokuvailta on meillä. Mitä katsottaisiin?"),
    (2, "Paras kahvinkeitin kahdelle", "Vanha keitin hajosi. Pannu, suodatin vai mutteripannu?"),
    (3, "Keittiön kaapinovien maalaus", "Ovet ovat melamiinia. Pysyykö maali, jos pohjan tekee huolella?"),
    (4, "Pyöräretki rantaraittia pitkin", "Suunnittelen kolmen päivän retkeä kesäkuuksi. Kuka lähtee mukaan?"),
    (5, "Hiljainen näppäimistö", "Etsin näppäimistöä, joka ei herätä nukkuvaa vauvaa."),
    (0, "Uusi teatteri", "Kävin katsomassa avajaisnäytöksen. Sali on hieno, mutta penkit ovat kovat."),
    (1, "Syntymäpäivälahja yhteisesti", "Liisa täyttää pyöreitä keväällä. Kerätäänkö yhteinen lahja?"),
    (2, "Linssikeitto, joka onnistuu aina", "Tässä ohje, jonka olen tehnyt varmaan sata kertaa."),
    (3, "Pihan lumityöt ja selkä", "Kolaaminen vei selän. Millaisia apuvälineitä teillä on?"),
    (4, "Vaellus syyskuussa", "Kolme yötä tuvissa ja päivämatkat alle viisitoista kilometriä."),
    (5, "Radio keittiöön", "Haluaisin tavallisen radion, jossa on nupit eikä sovellusta."),
    (0, "Mitä katsot tällä hetkellä?", "Kaipaan sarjaa, jonka jaksot ovat alle tunnin mittaisia."),
    (1, "Pikkujoulut", "Sopisiko kahdestoista päivä? Jokainen tuo jotain syötävää."),
    (2, "Sienikausi jatkuu yllättävän pitkään", "Suppilovahveroita löytyy yhä. Missä päin te olette käyneet?"),
    (3, "Lattian narina", "Narina kuuluu aina samasta kohdasta. Saako sen pois avaamatta lattiaa?"),
    (4, "Museokortti matkalla", "Mihin museoihin kortilla pääsee, jos lähtee junalla länsirannikolle?"),
    (5, "Pölynimurin korjaus", "Johto ei enää kelaudu sisään. Kannattaako jousta vaihtaa itse?"),
    (0, "Runoja ääneen luettuna", "Kuuntelin vanhoja äänitteitä. Onko teillä suosikkilukijoita?"),
    (1, "Kuoron kevätkonsertti, liput ja yhteiskyyti Turkuun ja takaisin", "Lippuja on varattu kymmenen. Autoihin mahtuu vielä kaksi."),
    (2, "Pullataikina yön yli", "Jääkaapissa kohotettu taikina on helpompi leipoa. Oletteko kokeilleet?"),
    (3, "Kirjahylly koko seinälle", "Teetättekö puusepällä vai kokoatteko valmiista osista?"),
    (4, "Maata pitkin Lissaboniin", "Kuusi junaa ja neljä päivää. Kerron tässä, miten matka sujuu."),
    (5, "Uuden puhelimen valinta", "Tärkeintä on, että akku kestää ja puhelin mahtuu taskuun."),
    (0, "Näyttely kaupungintalolla", "Pieni mutta hyvä valokuvanäyttely, avoinna tammikuun loppuun."),
    (1, "Uudenvuoden kävely", "Perinteinen kävely lähtee taas rannasta kello yksi."),
    (2, "Mitä tehdä kahdelle kilolle punajuuria?", "Naapuri toi kassillisen. Borssia on jo syöty."),
    (3, "Talvipuutarha parvekkeelle", "Mitkä kasvit selviävät lasitetulla parvekkeella ilman lämmitystä?"),
    (4, "Hiihtoloma ilman hiihtämistä", "Mitä Lapissa tekee, jos polvi ei kestä suksia?"),
    (5, "Kodin verkko katkeilee iltaisin", "Yhteys pätkii joka ilta kahdeksan jälkeen. Mistä aloittaisin?"),
    (0, "Lukupiirin seuraava kirja", "Ehdotuksia tähän ketjuun. Äänestetään sunnuntaina."),
    (1, "Saunavuoro perjantaina", "Vuoro on varattu kuudesta kahdeksaan. Ketkä tulevat?"),
    (2, "Glögi ilman sokeria", "Mausteet riittävät, kun mehu on hyvää. Oma sekoitukseni on tässä."),
    (3, "Joulukuusi ruukussa", "Voiko ruukkukuusen istuttaa pihalle keväällä?"),
];

const REPLIES: [&str; 8] = [
    "Kiitos, tämä oli hyödyllinen. Kokeilen viikonloppuna ja kerron, miten kävi.",
    "Meillä tehtiin samoin viime vuonna, ja hyvin toimi.\n\nAinoa hankaluus oli aikataulu: kaikkeen meni kaksi kertaa niin kauan kuin luulimme.",
    "Olen vähän eri mieltä. Halvempi vaihtoehto riittää useimmille.",
    "Minäkin olen kiinnostunut! Milloin tästä päätetään?",
    "Kysyin asiaa siskoltani, joka tietää näistä enemmän. Hänen mukaansa kannattaa odottaa tammikuuhun.",
    "Hyvä kysymys. En ole varma, mutta muistan lukeneeni, että vanha tapa on edelleen paras.",
    "Tässä kolme ehdotusta:\n\n- yksinkertainen\n- vähän parempi\n- se, jonka itse valitsisin",
    "Sopii minulle.",
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let usage = "usage: cargo run --example sample -- <3|40> <cards|classic> [port]";
    let args: Vec<String> = std::env::args().skip(1).collect();
    let unread = match args.first().map(String::as_str) {
        Some("3") => 3,
        Some("40") => 40,
        _ => bail!(usage),
    };
    let layout = match args.get(1).map(String::as_str) {
        Some(l @ ("cards" | "classic")) => l,
        _ => bail!(usage),
    };
    let port: u16 = match args.get(2) {
        Some(p) => p.parse().context(usage)?,
        None => 8765,
    };

    // Removed again when the program ends.
    let dir = tempfile::tempdir()?;
    let mut cfg = Config::for_tests(dir.path().to_path_buf());
    cfg.base_url = format!("http://127.0.0.1:{port}");
    cfg.listen = format!("127.0.0.1:{port}");
    std::fs::create_dir_all(cfg.uploads_dir())?;
    let db = slowpost::db::open(&cfg.db_path()).await?;
    let mail = Arc::new(FakeMailer::default());
    let app = App::new(db, cfg, mail.clone());
    let reader = fill(&app, &mail, unread).await?;
    sqlx::query("UPDATE members SET layout = ? WHERE id = ?")
        .bind(layout)
        .bind(reader.id)
        .execute(&app.db)
        .await?;

    auth::request_login(&app, &reader.email, app.now()).await?;
    println!("{unread} unread threads, layout: {layout}");
    println!("Open this link to sign in:");
    println!("  {}", login_link(&mail)?);
    println!("Stop with Ctrl-C. Start again for a fresh forum.");
    let listener = tokio::net::TcpListener::bind(&app.cfg.listen).await?;
    tokio::spawn(slowpost::scheduler::run(
        app.clone(),
        slowpost::scheduler::TICK,
    ));
    let router = slowpost::web::router(app);
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn login_link(mail: &FakeMailer) -> anyhow::Result<String> {
    let sent = mail.sent.lock().unwrap();
    let text = &sent.last().context("no email was sent")?.text;
    let link = text.lines().find(|l| l.contains("/login/"));
    Ok(link.context("no sign-in link")?.trim().to_string())
}

async fn join(
    app: &App,
    mail: &FakeMailer,
    by: Option<&Member>,
    name: &str,
    now: DateTime<Utc>,
) -> anyhow::Result<Member> {
    let role = if by.is_none() { "admin" } else { "member" };
    let (_, raw) = auth::create_invite(app, by, role, now).await?;
    let email = format!("{}@example.org", name.to_lowercase());
    auth::start_join(app, &raw, &email, name, now).await?;
    let link = login_link(mail)?;
    let token = link.rsplit('/').next().unwrap_or_default();
    let session = auth::redeem(app, token, now).await?;
    Ok(members::get(app, session.member_id).await?)
}

/// Six boards and 46 threads. The reader has read everything up to a week
/// ago; since then `unread` threads have something new. Every third of those
/// is an old thread read up to its second post, the rest are new.
async fn fill(app: &App, mail: &FakeMailer, unread: usize) -> anyhow::Result<Member> {
    let mut s = settings::load(app).await?;
    s.instance_name = "Kokeilufoorumi".into();
    s.language = slowpost::i18n::Lang::Fi;
    s.batched = false;
    settings::save(app, &s).await?;

    let start = app.now() - Duration::days(30);
    let admin = join(app, mail, None, "Pekka", start).await?;
    let reader = join(app, mail, Some(&admin), "Lukija", start).await?;
    let mut writers = vec![admin.clone()];
    for name in ["Liisa", "Jussi", "Anna", "Matti"] {
        writers.push(join(app, mail, Some(&admin), name, start).await?);
    }
    let mut board_ids = vec![];
    for (name, about) in BOARDS {
        board_ids.push(boards::create(app, &admin, name, about).await?.id);
    }

    let first_unread = THREADS.len() - unread;
    let is_old = |n: usize| n < first_unread || (n - first_unread).is_multiple_of(3);

    // (when, thread, reply): reply 0 opens the thread. Threads go out in
    // threes at the same moment, so equal times are part of it.
    let old = start + Duration::days(2);
    let recent = app.now() - Duration::days(6);
    let mut before = vec![];
    let mut since = vec![];
    for n in 0..THREADS.len() {
        if is_old(n) {
            let at = old + Duration::hours(8 * (n / 3) as i64);
            before.push((at, n, 0));
            before.push((at + Duration::hours(3), n, 1));
        }
        if n >= first_unread {
            let at = recent + Duration::hours(3 * ((n - first_unread) / 3) as i64);
            // None to three replies on a new thread, one to four on an old one.
            let first = if is_old(n) { 2 } else { 0 };
            let last = if is_old(n) { n % 4 + 2 } else { n % 4 };
            for r in first..=last {
                since.push((at + Duration::minutes(20 * (r - first) as i64), n, r));
            }
        }
    }
    before.sort();
    since.sort();

    let mut ids = vec![0; THREADS.len()];
    let read_until = before.len();
    for (step, (at, n, r)) in before.into_iter().chain(since).enumerate() {
        if step == read_until {
            let newest = posts::newest_seq(app).await?;
            for id in ids.iter().filter(|id| **id != 0) {
                posts::mark_read(app, &reader, *id, newest).await?;
            }
        }
        let (board, title, body) = THREADS[n];
        let by = &writers[(n + r) % writers.len()];
        if r == 0 {
            let board = board_ids[board];
            ids[n] = posts::new_thread(app, by, board, title, body, true, at)
                .await?
                .0
                .id;
        } else {
            posts::reply_now(app, by, ids[n], REPLIES[(n + 3 * r) % 8], at).await?;
        }
        posts::deliver_due(app, at).await?;
    }

    let found = posts::unread(app, &reader).await?.len();
    if found != unread {
        bail!("expected {unread} unread threads, made {found}");
    }
    Ok(reader)
}

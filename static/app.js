// Slowpost: optional niceties. Everything works without this file.
// - live Markdown preview (rendered by the server, so it matches the post)
// - draft autosave, and a question before unsaved writing is left behind
// - images added while you write: chosen, dropped or pasted
// - quoting a post, or the part of it you selected, into the reply
// - keyboard shortcuts (press ? on any page)
"use strict";

function debounce(fn, ms) {
  let t;
  return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
}

document.querySelectorAll("form[data-compose]").forEach((form) => {
  const body = form.querySelector("textarea[name=body]");
  const preview = form.querySelector(".preview");
  const saved = form.querySelector(".saved");
  const buttons = form.querySelectorAll("button[type=submit]");
  if (!body) return;

  // The buttons are named "action", which hides form.action: use the attribute.
  const target = () => form.getAttribute("action");
  // Images on their way have a stand-in in the text, which is never sent.
  const arriving = new Set();
  const text = () => {
    let v = body.value;
    arriving.forEach((mark) => { v = v.replace(mark, ""); });
    return v;
  };
  // Everything sent is numbered, buttons included, so that the server can tell
  // an earlier save that arrives late.
  const load = Math.random().toString(36).slice(2);
  let turn = 0;
  form.addEventListener("formdata", (e) => e.formData.set("turn", `${load}-${++turn}`));
  const data = (action) => {
    const fd = new FormData(form);
    fd.delete("image");
    fd.set("body", text());
    fd.set("action", action);
    return fd;
  };
  const post = (fd, more) => fetch(target(), { method: "POST", body: fd, credentials: "same-origin", ...more });
  const say = (msg, failed) => {
    if (!saved) return;
    saved.textContent = msg;
    saved.classList.toggle("failed", !!failed);
  };

  let asked = 0;
  const showPreview = debounce(async () => {
    const mine = ++asked;
    if (!text().trim()) { preview.innerHTML = ""; return; }
    const fd = new FormData();
    fd.set("body", text());
    try {
      const r = await fetch("/preview", { method: "POST", body: fd, credentials: "same-origin" });
      if (!r.ok || r.redirected) return;
      const html = await r.text();
      if (mine !== asked) return; // a later answer came first
      // Spoilers opened in the preview stay open while the text changes.
      const open = Array.from(preview.querySelectorAll("details.spoiler"), (d) => d.open);
      preview.innerHTML = html;
      preview.querySelectorAll("details.spoiler").forEach((d, i) => { d.open = open[i] || false; });
    } catch (_) { /* offline: no preview */ }
  }, 400);

  // ---- autosave: 3 seconds after the last key, and at least every 10 while
  // the writing goes on.
  const auto = form.dataset.autosave === "on";
  let dirty = "unsaved" in form.dataset; // something here isn't stored
  let failing = false; // the last save didn't work
  let conflict = false; // changed on another page: only a button can go on
  let leaving = false; // a button was pressed
  let saving = null; // the save on its way
  let soon, late;

  // The server's names for what is stored now and where it lives.
  const accept = (r) => {
    const next = r.headers.get("x-edit-url");
    if (next) { form.setAttribute("action", next); history.replaceState(null, "", next); }
    const was = r.headers.get("x-was");
    if (was && form.elements.was) form.elements.was.value = was;
  };
  const send = async (more) => {
    dirty = false;
    try {
      const r = await post(data("autosave"), more);
      // Refused, or sent to the sign-in page: nothing was saved.
      if (!r.ok || r.redirected) {
        dirty = failing = true;
        conflict = r.status === 409;
        say((conflict ? saved?.dataset.conflict : saved?.dataset.failed) || "", true);
        return;
      }
      failing = false;
      accept(r);
      say((saved?.dataset.label || "Draft saved {}").replace("{}", new Date().toTimeString().slice(0, 5)));
    } catch (_) {
      dirty = failing = true;
      say(saved?.dataset.failed || "", true);
      later(10000);
    }
  };
  const save = () => {
    clearTimeout(soon);
    clearTimeout(late);
    late = undefined;
    if (saving) return saving.then(save);
    if (!auto || !dirty || conflict || leaving) return Promise.resolve();
    return track(send({ signal: AbortSignal.timeout(10000) }));
  };
  function track(sent) {
    const all = Promise.all([saving, sent]).finally(() => { if (saving === all) saving = null; });
    saving = all;
    return all;
  }
  function later(ms) {
    clearTimeout(soon);
    soon = setTimeout(save, ms);
  }
  const watch = () => {
    if (!watching) addEventListener("beforeunload", leave);
    watching = true;
  };
  const changed = () => {
    dirty = true;
    watch();
    if (!auto) return;
    later(3000);
    late ??= setTimeout(save, 10000);
  };

  const unsaved = () => !leaving && (dirty || saving || uploads.size > 0);
  // A link or another form on the page: save first, then go on. If that
  // didn't work, or takes long, the browser asks (below).
  let passing = false;
  const saveFirst = (e, go) => {
    if (passing || e.defaultPrevented || !auto || !unsaved()) return;
    e.preventDefault();
    Promise.race([save(), new Promise((r) => { setTimeout(r, 3000); })]).then(() => {
      passing = true;
      go();
      passing = false;
    });
  };
  document.addEventListener("click", (e) => {
    const a = e.target.closest?.("a[href]");
    if (!a || e.button || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
    if ((a.target && a.target !== "_self") || a.hasAttribute("download")) return;
    if (a.hash && a.href.split("#")[0] === location.href.split("#")[0]) return; // on this page
    saveFirst(e, () => location.assign(a.href));
  });
  document.addEventListener("submit", (e) => {
    if (e.target !== form) saveFirst(e, () => e.target.requestSubmit(e.submitter));
  });
  // Any other way: the browser asks, because only an answer from the server
  // tells that the text is stored. It's sent all the same. A request that
  // outlives its page holds 64 KB at most, line breaks as two characters.
  let watching = false;
  function leave(e) {
    if (!unsaved()) return;
    e.preventDefault();
    const fits = new Blob([text().replace(/\n/g, "\r\n")]).size < 60000;
    if (auto && dirty && fits && !conflict) track(send({ keepalive: true }));
  }
  document.addEventListener("visibilitychange", () => { if (document.hidden) save(); });

  body.addEventListener("input", () => {
    showPreview();
    changed();
    if (!failing) say("");
  });
  const title = form.querySelector("input[name=title]");
  title?.addEventListener("input", changed);
  // Enter would press the form's first button; the text comes next.
  title?.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.ctrlKey && !e.metaKey && !e.isComposing) { e.preventDefault(); body.focus(); }
  });
  // The "send later" time is saved with the draft too.
  form.querySelector("input[name=send_at]")?.addEventListener("input", changed);
  if (body.value.trim()) showPreview();
  if (dirty) changed();

  // ---- the buttons
  let waiting = false;
  let unstick;
  const free = () => {
    clearTimeout(unstick);
    leaving = false;
    buttons.forEach((b) => { b.disabled = false; });
  };
  form.addEventListener("submit", (e) => {
    if (leaving) { e.preventDefault(); return; } // pressed twice
    // A save or an image on its way comes first: it may give the draft its
    // address, and nothing is sent without an image that was meant to be in it.
    if (saving || uploads.size) {
      e.preventDefault();
      if (waiting) return;
      waiting = true;
      const button = e.submitter;
      Promise.all([saving, ...uploads]).then((done) => {
        waiting = false;
        if (!done.includes(false)) form.requestSubmit(button);
      });
      return;
    }
    leaving = true;
    clearTimeout(soon);
    clearTimeout(late);
    late = undefined;
    // Once is enough. After this event, so that the pressed button is sent;
    // pressable again soon, in case the page is still here.
    setTimeout(() => buttons.forEach((b) => { b.disabled = true; }));
    unstick = setTimeout(() => { free(); dirty = true; }, 10000);
  });
  // Back on a page whose text was sent: that text is stored.
  addEventListener("pagehide", () => { clearTimeout(unstick); if (leaving) dirty = false; });
  addEventListener("pageshow", (e) => { if (e.persisted) free(); });

  // ---- images: choosing, dropping or pasting one uploads it while the
  // writing goes on, and puts it where the cursor was.
  const uploads = new Set();
  const trouble = form.querySelector(".image-problem");
  let count = 0;
  let touched = false;
  body.addEventListener("focus", () => { touched = true; });
  const place = (mark) => {
    const at = touched ? body.selectionEnd : body.value.length;
    const before = body.value.slice(0, at);
    const after = body.value.slice(at);
    const gap = (s) => (s === "" || /^\n\n|\n\n$/.test(s) ? "" : /^\n|\n$/.test(s) ? "\n" : "\n\n");
    body.setRangeText(gap(before) + mark + (after ? gap(after) : "\n\n"), at, at, "end");
  };
  // Resolves to whether the image is in the text.
  const upload = async (image, mark) => {
    let found = "";
    let problem = "";
    try {
      // The text first, so that the draft exists and is up to date.
      dirty = true;
      await save();
      const fd = data("attach");
      fd.set("image", image);
      const r = await post(fd);
      const answer = await r.text();
      if (r.ok && !r.redirected) { found = answer; accept(r); }
      else problem = (r.status === 400 && answer.length < 300 && answer) || trouble.dataset.text;
    } catch (_) { problem = trouble.dataset.text; }
    arriving.delete(mark);
    const at = body.value.indexOf(mark);
    if (at >= 0) {
      // "preserve" keeps the cursor of someone who went on writing meanwhile.
      body.setRangeText(found, at, at + mark.length, "preserve");
      body.dispatchEvent(new Event("input"));
    }
    if (problem) { trouble.textContent = problem; trouble.hidden = false; }
    return !problem;
  };
  const take = (files) => {
    const images = Array.from(files || []).filter((f) => f.type.startsWith("image/"));
    if (images.length) { trouble.hidden = true; watch(); }
    images.forEach((image) => {
      const mark = `![${trouble.dataset.adding} ${++count}…]()`;
      arriving.add(mark);
      place(mark);
      // One after another, in the order they were given.
      const job = Promise.all(uploads).then(() => upload(image, mark));
      uploads.add(job);
      job.finally(() => uploads.delete(job));
    });
    return images.length > 0;
  };
  const file = form.querySelector("input[type=file][name=image]");
  const button = form.querySelector("button[value=upload]");
  if (file && button) {
    button.hidden = true; // choosing the file is enough
    file.addEventListener("change", () => { if (take(file.files)) file.value = ""; });
    body.addEventListener("paste", (e) => {
      // A spreadsheet copies its cells as text and as a picture of them.
      const c = e.clipboardData;
      const cells = c?.types.includes("text/plain") && c.types.includes("text/html");
      if (c && !cells && take(c.files)) e.preventDefault();
    });
    form.addEventListener("dragover", (e) => {
      if (e.dataTransfer && Array.from(e.dataTransfer.types).includes("Files")) {
        e.preventDefault();
        form.classList.add("dragging");
      }
    });
    form.addEventListener("dragleave", (e) => {
      if (!form.contains(e.relatedTarget)) form.classList.remove("dragging");
    });
    form.addEventListener("drop", (e) => {
      form.classList.remove("dragging");
      if (e.dataTransfer && take(e.dataTransfer.files)) e.preventDefault();
    });
  }

  // Ctrl/Cmd+Enter sends (or saves an edit); Ctrl/Cmd+S saves the draft;
  // Ctrl/Cmd+K makes a link. (Images: paste or drop them; no key is free
  // of browsers and password managers.)
  form.addEventListener("keydown", (e) => {
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    if (e.target === body && !e.shiftKey && (e.key === "k" || e.key === "K")) {
      e.preventDefault();
      insertLink(body);
      body.dispatchEvent(new Event("input"));
    } else if (e.key === "Enter") {
      const b = form.querySelector("button[value=send]") || form.querySelector("button[value=save]");
      if (b) { e.preventDefault(); form.requestSubmit(b); }
    } else if (e.key === "s" || e.key === "S") {
      const b = form.querySelector("button[value=draft]") || form.querySelector("button[value=save]");
      if (b) { e.preventDefault(); form.requestSubmit(b); }
    }
  });
});

// Forms that are saved only by their button: ask before what was typed in
// one is lost to another button or a link.
document.querySelectorAll("form[data-guard]").forEach((form) => {
  const ask = (e) => e.preventDefault();
  // One that was refused and given back isn't saved either.
  if (form.hasAttribute("data-unsaved")) addEventListener("beforeunload", ask);
  form.addEventListener("input", () => addEventListener("beforeunload", ask));
  form.addEventListener("submit", () => removeEventListener("beforeunload", ask));
});

// [text](address): the selection becomes the text, or the address if it
// looks like one; whatever is left to type is selected. Spaces and line
// breaks at either end of the selection stay outside the link.
function insertLink(area) {
  const raw = area.value.slice(area.selectionStart, area.selectionEnd);
  // Only spaces selected: the link goes where the selection began.
  const blank = raw.trim() === "";
  const start = area.selectionStart + (blank ? 0 : raw.length - raw.trimStart().length);
  const end = blank ? start : area.selectionEnd - (raw.length - raw.trimEnd().length);
  const sel = area.value.slice(start, end);
  const isUrl = /^(https?:\/\/|\/)\S+$/.test(sel);
  const text = isUrl ? "" : sel;
  const url = isUrl ? sel : "https://";
  area.focus();
  area.setRangeText(`[${text}](${url})`, start, end, "end");
  if (isUrl) {
    // Cursor between the brackets, for the text.
    area.setSelectionRange(start + 1, start + 1);
  } else {
    // The address selected, ready to be typed over.
    const at = start + text.length + 3;
    area.setSelectionRange(at, at + url.length);
  }
}

// Quote: a whole post, or the part of it that is selected, added to the end
// of the reply. The server writes the quotation; without this script the link
// does the same by loading the page again. Nothing here leaves the page, since
// the reply may hold writing that isn't saved.
const quoting = new Set(); // posts whose quotation is on its way

function addQuote(reply, quote) {
  // Read the text now, not when the quote was asked for, and leave every
  // character of it alone. (`quote_gap` in markdown.rs is the same rule.)
  const v = reply.value;
  const gap = v === "" || v.endsWith("\n\n") ? "" : v.endsWith("\n") ? "\n" : "\n\n";
  const writing = document.activeElement === reply;
  // "preserve" keeps the cursor of someone who went on writing meanwhile.
  reply.setRangeText(gap + quote, v.length, v.length, "preserve");
  reply.dispatchEvent(new Event("input"));
  if (writing) return;
  reply.focus();
  reply.setSelectionRange(reply.value.length, reply.value.length);
  reply.scrollIntoView({ block: "center" });
}

async function fetchQuote(post, reply, { text, spoiler }) {
  const id = post.querySelector("a[data-quote]").dataset.quote;
  if (quoting.has(id)) return; // pressed twice: once is enough
  quoting.add(id);
  post.querySelector(".quote-failed")?.remove();
  try {
    const r = await fetch("/p/" + id + "/quote", {
      method: text ? "POST" : "GET",
      body: text ? new URLSearchParams(spoiler === undefined ? { text } : { text, spoiler }) : undefined,
      credentials: "same-origin",
      redirect: "error", // signed out: the sign-in page is no quotation
      signal: AbortSignal.timeout(15000),
    });
    if (!r.ok) throw new Error(String(r.status));
    addQuote(reply, await r.text());
  } catch (_) {
    const note = document.getElementById("quote-failed").content.cloneNode(true);
    note.querySelector("button").addEventListener("click", () => fetchQuote(post, reply, { text, spoiler }));
    post.querySelector("footer.actions").append(note);
  } finally {
    quoting.delete(id);
  }
}

// The selected text that is in this post, "" if none is, and the title of the
// open spoiler it was taken from, so that it is quoted as one. A selection can run
// into the next post: only this one's part may be quoted under its author's
// name.
function selectedIn(post) {
  const sel = window.getSelection();
  const body = post.querySelector(".body");
  if (!sel || sel.isCollapsed || !sel.rangeCount) return { text: "" };
  const range = sel.getRangeAt(0).cloneRange();
  if (!range.intersectsNode(body)) return { text: "" };
  if (!body.contains(range.startContainer)) range.setStart(body, 0);
  if (!body.contains(range.endContainer)) range.setEnd(body, body.childNodes.length);
  // The selection, unlike a range, gives the text with its line breaks.
  sel.removeAllRanges();
  sel.addRange(range);
  const from = Array.from(body.querySelectorAll("details.spoiler[open]")).find((d) => range.intersectsNode(d));
  return { text: sel.toString().trim(), spoiler: from && (from.querySelector("summary b")?.textContent || "") };
}

// False when there is no reply box to add to.
function quotePost(post) {
  const reply = document.querySelector("#reply textarea[name=body]");
  if (!post || !reply) return false;
  fetchQuote(post, reply, selectedIn(post));
  return true;
}

document.querySelectorAll("a[data-quote]").forEach((a) => {
  a.addEventListener("click", (e) => {
    if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return; // a new tab or window
    if (quotePost(a.closest("article.post"))) e.preventDefault();
  });
});

document.querySelectorAll("input[data-select-on-focus]").forEach((i) => {
  i.addEventListener("focus", () => i.select());
});

// ---------------------------------------------------------------- keyboard

(() => {
  // Posts inside a closed fold aren't drawn, so they're skipped.
  const items = () => Array.from(document.querySelectorAll("main [data-nav-item]"))
    .filter((el) => el.getClientRects().length > 0);
  // The selection is the element itself, not a position: opening or
  // closing a fold changes which posts are drawn, and so every position.
  let current = null;
  const drawn = (el) => el && el.isConnected && el.getClientRects().length > 0;
  const selected = () => {
    if (drawn(current)) return current;
    if (current) current.classList.remove("kb-selected");
    current = null;
    return null;
  };
  const step = (d) => {
    const list = items();
    if (!list.length) return;
    const at = list.indexOf(selected());
    const focus = focused();
    let i;
    if (at >= 0) i = Math.max(0, Math.min(list.length - 1, at + d));
    else if (!focus) i = 0;
    else {
      // Go on from the control in focus: the row it is in, else the nearest.
      const after = list.findIndex((el) => el.contains(focus)
        || focus.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING);
      const next = after < 0 ? list.length : after;
      i = d > 0 ? Math.min(next, list.length - 1) : Math.max(next - 1, 0);
    }
    // One of the two at a time: Enter now means the row.
    if (focus) focus.blur();
    list.forEach((el) => el.classList.remove("kb-selected"));
    current = list[i];
    current.classList.add("kb-selected");
    current.scrollIntoView({ block: "nearest" });
  };
  // A selection folded away is dropped at once, so nothing acts on it.
  document.querySelectorAll("details.fold").forEach((d) => d.addEventListener("toggle", selected));
  // Moving the focus to a control means that control, so the selection goes:
  // two places on the page can't both be what Enter opens. Focus on something
  // in the row, in a text field or in the shortcuts dialog leaves it alone.
  document.addEventListener("focusin", (e) => {
    if (!current || current.contains(e.target) || typing(e.target) || e.target.closest("dialog")) return;
    current.classList.remove("kb-selected");
    current = null;
  });
  const focused = () => {
    const el = document.activeElement;
    return el && el !== document.body && !typing(el) ? el : null;
  };
  const typing = (el) => el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
  // As a click, so that unsaved writing is saved on the way.
  const visit = (to) => {
    const a = document.createElement("a");
    a.href = to;
    document.body.append(a);
    a.click();
    a.remove();
  };
  let pendingG = false;
  const dialog = document.getElementById("shortcuts");

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && typing(document.activeElement)) { document.activeElement.blur(); return; }
    if (e.ctrlKey || e.metaKey || e.altKey || typing(e.target)) return;
    if (pendingG) {
      pendingG = false;
      const to = { n: "/", b: "/boards", y: "/mine", m: "/members" }[e.key];
      if (to) { e.preventDefault(); visit(to); }
      return;
    }
    // Use the resulting character. On Finnish keyboards / requires Shift.
    switch (e.key) {
      case "g": pendingG = true; setTimeout(() => { pendingG = false; }, 1200); break;
      case "/": {
        const s = document.querySelector("input[data-search]");
        if (s) { e.preventDefault(); s.focus(); s.select(); }
        break;
      }
      case "?": if (dialog) { e.preventDefault(); dialog.showModal(); } break;
      case "j": e.preventDefault(); step(1); break;
      case "k": e.preventDefault(); step(-1); break;
      case "o": case "Enter": {
        // A link, button or menu in focus does what Enter does to it.
        if (e.key === "Enter" && focused()?.matches("a[href], button, summary")) break;
        const el = selected();
        const a = el?.querySelector("a[data-nav-open]");
        if (a) { e.preventDefault(); a.click(); }
        break;
      }
      case "r": {
        const reply = document.querySelector("#reply textarea[name=body]");
        if (reply) {
          e.preventDefault();
          reply.focus();
          reply.setSelectionRange(reply.value.length, reply.value.length);
          reply.scrollIntoView({ block: "center" });
        }
        break;
      }
      case "q": {
        const post = selected();
        if (post?.querySelector("a[data-quote]") && quotePost(post)) e.preventDefault();
        break;
      }
      default: break;
    }
  });
})();

// ---------------------------------------------------------------- passkeys

(() => {
  if (!window.PublicKeyCredential || !navigator.credentials) return;
  const b64 = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf)))
    .replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  const unb64 = (s) => {
    const t = s.replace(/-/g, "+").replace(/_/g, "/");
    const bin = atob(t + "===".slice((t.length + 3) % 4));
    return Uint8Array.from(bin, (c) => c.charCodeAt(0));
  };
  const post = async (url, body) => {
    const r = await fetch(url, {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body || {}),
    });
    const data = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(data.error || document.body.dataset.errorText || "Something went wrong.");
    return data;
  };
  const show = (box, msg) => {
    const p = box.querySelector(".passkey-error");
    if (p) { p.textContent = msg; p.hidden = !msg; }
  };
  const cancelled = (e) => e && (e.name === "NotAllowedError" || e.name === "AbortError");

  const reg = document.querySelector("[data-passkey-register]");
  if (reg) {
    reg.hidden = false;
    const button = reg.querySelector("button");
    button.addEventListener("click", async () => {
      show(reg, "");
      button.disabled = true;
      try {
        const o = await post("/passkeys/register/options");
        o.challenge = unb64(o.challenge);
        o.user.id = unb64(o.user.id);
        o.excludeCredentials = o.excludeCredentials.map((c) => ({ ...c, id: unb64(c.id) }));
        const cred = await navigator.credentials.create({ publicKey: o });
        await post("/passkeys/register", {
          clientDataJson: b64(cred.response.clientDataJSON),
          attestationObject: b64(cred.response.attestationObject),
          name: reg.querySelector("input[name=passkey_name]").value,
        });
        location.href = "/profile?notice=" + encodeURIComponent("Passkey added. Next time, sign in with it.");
      } catch (e) {
        if (e && e.name === "InvalidStateError") show(reg, reg.dataset.existsText || "This device already has a passkey for this forum.");
        else if (!cancelled(e)) show(reg, e.message || String(e));
      } finally {
        button.disabled = false;
      }
    });
  }

  const login = document.querySelector("[data-passkey-login]");
  if (login) {
    login.hidden = false;
    const button = login.querySelector("button");
    button.addEventListener("click", async () => {
      show(login, "");
      try {
        const o = await post("/passkeys/login/options");
        o.challenge = unb64(o.challenge);
        const cred = await navigator.credentials.get({ publicKey: o });
        const r = await post("/passkeys/login", {
          id: b64(cred.rawId),
          clientDataJson: b64(cred.response.clientDataJSON),
          authenticatorData: b64(cred.response.authenticatorData),
          signature: b64(cred.response.signature),
        });
        location.href = r.redirect || "/";
      } catch (e) {
        if (!cancelled(e)) show(login, e.message || String(e));
      }
    });
  }
})();

// A link to a post inside a fold of read posts opens the fold.
(() => {
  function reveal() {
    const id = decodeURIComponent(location.hash.slice(1));
    const el = id && document.getElementById(id);
    const fold = el && el.closest("details.fold");
    if (fold && !fold.open) {
      fold.open = true;
      el.scrollIntoView();
    }
  }
  reveal();
  window.addEventListener("hashchange", reveal);
})();

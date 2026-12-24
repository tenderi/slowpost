// Slowpost: optional niceties. Everything works without this file.
// - live Markdown preview (rendered by the server, so it matches the post)
// - draft autosave
// - images by drag and drop or paste
// - quoting a post, or the part of it you selected, into the reply
// - keyboard shortcuts (press ? on any page)
"use strict";

function debounce(fn, ms) {
  let t;
  return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
}

function formData(form, action) {
  const fd = new FormData(form);
  fd.delete("image");
  fd.set("action", action);
  return fd;
}

document.querySelectorAll("form[data-compose]").forEach((form) => {
  const body = form.querySelector("textarea[name=body]");
  const preview = form.querySelector(".preview");
  const saved = form.querySelector(".saved");
  if (!body) return;

  const showPreview = debounce(async () => {
    if (!body.value.trim()) { preview.innerHTML = ""; return; }
    const fd = new FormData();
    fd.set("body", body.value);
    try {
      const r = await fetch("/preview", { method: "POST", body: fd, credentials: "same-origin" });
      if (!r.ok) return;
      const html = await r.text();
      // Spoilers opened in the preview stay open while the text changes.
      const open = Array.from(preview.querySelectorAll("details.spoiler"), (d) => d.open);
      preview.innerHTML = html;
      preview.querySelectorAll("details.spoiler").forEach((d, i) => { d.open = open[i] || false; });
    } catch (_) { /* offline: no preview */ }
  }, 400);

  // The buttons are named "action", which hides form.action: use the attribute.
  const target = () => form.getAttribute("action");
  let dirty = false;
  // A failure stays on screen until a save works.
  const notSaved = () => {
    dirty = true;
    if (saved) { saved.textContent = saved.dataset.failed; saved.classList.add("failed"); }
  };
  const autosave = debounce(async () => {
    if (!dirty || form.dataset.autosave !== "on") return;
    dirty = false;
    try {
      const r = await fetch(target(), { method: "POST", body: formData(form, "autosave"), credentials: "same-origin" });
      // Refused, or sent to the sign-in page: nothing was saved.
      if (!r.ok || r.redirected) { notSaved(); return; }
      const next = r.headers.get("x-edit-url");
      if (next) { form.setAttribute("action", next); history.replaceState(null, "", next); }
      if (saved) {
        saved.classList.remove("failed");
        const now = new Date();
        saved.textContent = (saved.dataset.label || "Draft saved {}").replace("{}", now.toTimeString().slice(0, 5));
      }
    } catch (_) { notSaved(); }
  }, 3000);

  const onInput = () => { dirty = true; showPreview(); autosave(); if (saved && !saved.classList.contains("failed")) saved.textContent = ""; };
  body.addEventListener("input", onInput);
  const title = form.querySelector("input[name=title]");
  if (title) title.addEventListener("input", () => { dirty = true; autosave(); });
  // The "send later" time is saved with the draft too.
  const sendAt = form.querySelector("input[name=send_at]");
  if (sendAt) sendAt.addEventListener("input", () => { dirty = true; autosave(); });
  if (body.value.trim()) showPreview();

  // Pressing a submit button saves for real; don't autosave on top of it.
  form.addEventListener("submit", () => { dirty = false; });

  // Choosing a file uploads it straight away (the draft is saved with it).
  const file = form.querySelector("input[type=file][name=image]");
  const upload = form.querySelector("button[value=upload]");
  if (file && upload) {
    file.addEventListener("change", () => { if (file.files.length) form.requestSubmit(upload); });
    const takeImage = (files) => {
      const img = Array.from(files || []).find((f) => f.type.startsWith("image/"));
      if (!img) return false;
      const dt = new DataTransfer();
      dt.items.add(img);
      file.files = dt.files;
      form.requestSubmit(upload);
      return true;
    };
    body.addEventListener("paste", (e) => {
      if (takeImage(e.clipboardData && e.clipboardData.files)) e.preventDefault();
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
      if (e.dataTransfer && takeImage(e.dataTransfer.files)) e.preventDefault();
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
  let pendingG = false;
  const dialog = document.getElementById("shortcuts");

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && typing(document.activeElement)) { document.activeElement.blur(); return; }
    if (e.ctrlKey || e.metaKey || e.altKey || typing(e.target)) return;
    if (pendingG) {
      pendingG = false;
      const to = { n: "/", b: "/boards", y: "/mine", m: "/members" }[e.key];
      if (to) { e.preventDefault(); location.href = to; }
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
        if (a) { e.preventDefault(); location.href = a.href; }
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

// Slowpost: optional niceties. Everything works without this file.
// - live Markdown preview (rendered by the server, so it matches the post)
// - draft autosave
// - quoting the part of a post you selected
// - selecting an invite link on focus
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
    if (!body.value.trim()) { preview.hidden = true; preview.innerHTML = ""; return; }
    const fd = new FormData();
    fd.set("body", body.value);
    try {
      const r = await fetch("/preview", { method: "POST", body: fd, credentials: "same-origin" });
      if (r.ok) { preview.innerHTML = await r.text(); preview.hidden = false; }
    } catch (_) { /* offline: no preview */ }
  }, 500);

  // The buttons are named "action", which hides form.action: use the attribute.
  const target = () => form.getAttribute("action");
  let dirty = false;
  const autosave = debounce(async () => {
    if (!dirty || form.dataset.autosave !== "on") return;
    dirty = false;
    try {
      const r = await fetch(target(), { method: "POST", body: formData(form, "autosave"), credentials: "same-origin" });
      const next = r.headers.get("x-edit-url");
      if (next) { form.setAttribute("action", next); history.replaceState(null, "", next); }
      if (r.ok && saved) {
        const now = new Date();
        saved.textContent = "Draft saved " + now.toTimeString().slice(0, 5);
      }
    } catch (_) { dirty = true; }
  }, 3000);

  const onInput = () => { dirty = true; showPreview(); autosave(); if (saved) saved.textContent = ""; };
  body.addEventListener("input", onInput);
  const title = form.querySelector("input[name=title]");
  if (title) title.addEventListener("input", () => { dirty = true; autosave(); });
  if (body.value.trim()) showPreview();

  // Pressing a submit button saves for real; don't autosave on top of it.
  form.addEventListener("submit", () => { dirty = false; });

  // Choosing a file uploads it straight away.
  const file = form.querySelector("input[type=file][name=image]");
  const upload = form.querySelector("button[value=upload]");
  if (file && upload) {
    file.addEventListener("change", () => { if (file.files.length) form.requestSubmit(upload); });
  }
});

// Quote: with text selected inside the post, quote just that.
document.querySelectorAll("a[data-quote]").forEach((a) => {
  a.addEventListener("click", (e) => {
    const post = a.closest("article.post");
    const reply = document.querySelector("#reply textarea[name=body]");
    if (!post || !reply) return;
    const sel = window.getSelection();
    const text = sel && !sel.isCollapsed && post.querySelector(".body").contains(sel.anchorNode)
      ? sel.toString() : null;
    if (!text) return; // the link quotes the whole post via the server
    e.preventDefault();
    const author = (post.dataset.author || "").replace(/[*\n]/g, "");
    const lines = text.trim().split("\n").map((l) => (l.trim() ? "> " + l : ">"));
    const quote = "> **" + author + "** wrote:\n>\n" + lines.join("\n") + "\n\n";
    reply.value = reply.value.trim() ? reply.value.replace(/\s*$/, "") + "\n\n" + quote : quote;
    reply.dispatchEvent(new Event("input"));
    reply.focus();
    reply.setSelectionRange(reply.value.length, reply.value.length);
    reply.scrollIntoView({ block: "center" });
  });
});

document.querySelectorAll("input[data-select-on-focus]").forEach((i) => {
  i.addEventListener("focus", () => i.select());
});

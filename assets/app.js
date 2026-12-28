// A changed list or sort applies at once. Without this script, the Search button does it.
document.addEventListener("change", (event) => {
  if (event.target.matches("select[data-submit]")) event.target.form.requestSubmit();
});

// Open moves the item page to the feedback, ready for the way back (a middle click counts).
const opened = (event) => {
  if (event.button > 1 || !event.target.closest("[data-open]")) return;
  const feedback = document.querySelector(".feedback");
  feedback.scrollIntoView({ block: "start" });
  feedback.focus({ preventScroll: true });
};
document.addEventListener("click", opened);
document.addEventListener("auxclick", opened);

// The time each importance leaves follows the list picked.
document.addEventListener("change", (event) => {
  if (!event.target.matches(".item-form select[name=list_id]")) return;
  const { dataset } = event.target.selectedOptions[0];
  for (const ttl of event.target.form.querySelectorAll("[data-ttl]")) ttl.textContent = dataset[ttl.dataset.ttl];
});

// The file picker offers the files of the source picked, which the browser may restore.
const narrow = () => {
  const picked = document.querySelector("[data-accept]:checked");
  if (picked) picked.form.elements.file.accept = picked.dataset.accept;
};
document.addEventListener("change", narrow);
window.addEventListener("pageshow", narrow);

// The add panel opens ready for a URL. (toggle does not bubble)
document.addEventListener("toggle", (event) => {
  if (event.target.matches("details.add[open]")) event.target.querySelector("[name=url]").focus();
}, true);

// A picked tag completes the field.
document.addEventListener("click", (event) => {
  const choice = event.target.closest("[data-fill]");
  if (!choice) return;
  const field = choice.form.elements.tags;
  field.value = choice.dataset.fill;
  field.focus();
  choice.parentElement.replaceChildren();
});

// The icon picked for a list shows on its button. A click or Enter picks and closes; the arrow
// keys, which also click, only move.
const showIcon = () => {
  const button = document.querySelector(".icon-choice");
  const picked = document.querySelector("#icon-picker input:checked");
  if (!button || !picked) return;
  const icon = picked.nextElementSibling.querySelector("svg");
  button.replaceChildren(...(icon ? [icon.cloneNode(true)] : []));
  button.setAttribute("aria-label", `${button.dataset.label}, ${picked.getAttribute("aria-label")}`);
};
document.addEventListener("change", (event) => {
  if (event.target.matches("#icon-picker input")) showIcon();
});
document.addEventListener("click", (event) => {
  if (event.detail && event.target.matches("#icon-picker input")) event.target.closest("[popover]").hidePopover();
});
document.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" || !event.target.matches("#icon-picker input")) return;
  event.preventDefault();
  event.target.closest("[popover]").hidePopover();
});
// The browser may restore a choice on the way back.
window.addEventListener("pageshow", showIcon);

// Fields of one line that wrap: Enter sends the form, as in an input.
document.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" || event.isComposing || !event.target.matches("textarea.line")) return;
  event.preventDefault();
  event.target.form.requestSubmit();
});

// Adding reads the page, which takes seconds: the button says so, and a second click waits.
const swap = (button, busy) => {
  button.ariaDisabled = busy ? "true" : null;
  [button.textContent, button.dataset.busy] = [button.dataset.busy, button.textContent];
};
document.addEventListener("submit", (event) => {
  const button = event.target.querySelector("[data-busy]");
  if (!button) return;
  if (button.ariaDisabled) event.preventDefault();
  else swap(button, true);
});
// Back to a page the browser kept as it was.
window.addEventListener("pageshow", (event) => {
  if (event.persisted) document.querySelectorAll("[data-busy][aria-disabled]").forEach((button) => swap(button, false));
});

// Refresh reads the page too, but through htmx, which swaps in the item alone.
const refresh = document.querySelector("button.refresh");
if (refresh) {
  const state = document.getElementById("refresh-state");
  // A lost session answers with the login page, which has no item to swap in.
  const answered = ({ detail: { xhr } }) => xhr.status === 200 && xhr.responseURL.endsWith("/refresh");
  refresh.addEventListener("htmx:beforeRequest", () => {
    swap(refresh, true);
    state.textContent = "";
  });
  refresh.addEventListener("htmx:beforeOnLoad", (event) => {
    if (!answered(event)) event.preventDefault();
  });
  refresh.addEventListener("htmx:afterRequest", (event) => {
    swap(refresh, false);
    if (!answered(event)) state.textContent = state.dataset.failed;
  });
}

// The Tags page: typing narrows the index, accents aside; Enter opens the first tag left.
const tagFilter = document.getElementById("tag-filter");
if (tagFilter) {
  const plain = (text) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().trim();
  const input = tagFilter.querySelector("input");
  const none = document.querySelector(".no-match");
  const left = () => document.querySelector(".tag-index li:not([hidden]) a");
  const narrow = () => {
    const word = plain(input.value);
    for (const section of document.querySelectorAll(".tag-index section")) {
      for (const tag of section.querySelectorAll("li")) tag.hidden = !plain(tag.querySelector("span").textContent).includes(word);
      section.hidden = !section.querySelector("li:not([hidden])");
    }
    const top = document.querySelector(".top-tags");
    if (top) top.hidden = word !== "";
    none.textContent = left() ? "" : none.dataset.none;
  };
  tagFilter.hidden = false;
  input.addEventListener("input", narrow);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing && input.value.trim()) left()?.click();
  });
  // Back to the page, the browser may restore what was typed.
  window.addEventListener("pageshow", narrow);
}

// The Grid layout: cards are dealt to the columns in turn (1 2 3 4 1 2 3 4), so rank reads from
// left to right, and keep their own height. All sit in one grid row, moved down by a margin. A card that changes or leaves only moves
// those under it; a new width deals them all again.
const grid = document.querySelector("[data-layout=grid] .queue");
if (grid) {
  let width;
  let columns;
  const pack = () => {
    grid.classList.add("packed");
    if (grid.clientWidth !== width) columns = new Map();
    width = grid.clientWidth;
    const style = getComputedStyle(grid);
    const gap = parseFloat(style.columnGap);
    const ends = style.gridTemplateColumns.split(" ").map(() => 0);
    const cards = [...grid.children].map((card) => [card, card.getBoundingClientRect().height]);
    for (const [card, height] of cards) {
      if (!columns.has(card)) columns.set(card, columns.size % ends.length);
      const column = columns.get(card);
      card.style.gridArea = `1 / ${column + 1}`;
      card.style.marginTop = `${ends[column]}px`;
      ends[column] += height + gap;
    }
  };
  pack();
  // Also told when a card is removed.
  const sizes = new ResizeObserver(pack);
  for (const card of grid.children) sizes.observe(card);
}

// Copies the text of the element a button names. Browsers only allow it over https or on this
// machine; elsewhere the button does not show.
if (navigator.clipboard) document.documentElement.classList.add("can-copy");
document.addEventListener("click", async (event) => {
  const button = event.target.closest("[data-copy]");
  if (!button) return;
  const state = button.parentElement.querySelector("[role=status]");
  state.textContent = "";
  const text = document.getElementById(button.dataset.copy).textContent;
  const copied = await navigator.clipboard.writeText(text).then(() => true, () => false);
  state.textContent = copied ? button.dataset.copied : button.dataset.failed;
});

// My note saves as I type (the hx- attributes of its field). Here: how that went, and never losing
// text. Only a 204 is a save: a lost session answers with the login page.
const note = document.querySelector("textarea[name=note]");
if (note) {
  const state = document.querySelector(".note-state");
  let unsaved = false;
  let sent = null; // The text on its way, else null.
  let held = null; // The button waiting for it.
  const show = (what) => {
    state.textContent = state.dataset[what] ?? "";
    state.classList.toggle("failed", what === "failed");
  };
  note.addEventListener("input", () => {
    unsaved = true;
    // A failure stays shown until a save works.
    if (!state.classList.contains("failed")) show("");
  });
  // Leaving the field saves at once: the delayed save then has nothing left to do.
  note.addEventListener("htmx:configRequest", (event) => {
    if (!unsaved) event.preventDefault();
  });
  note.addEventListener("htmx:beforeRequest", () => {
    sent = note.value;
    show("saving");
  });
  note.addEventListener("htmx:afterRequest", (event) => {
    const saved = event.detail.xhr.status === 204;
    if (saved) unsaved = note.value !== sent;
    show(!saved ? "failed" : unsaved ? "" : "saved");
    sent = null;
    const button = held;
    held = null;
    // After a failure the page stays, with the text; the same button then sends it itself.
    if (saved && button) button.form.requestSubmit(button);
  });
  document.addEventListener("submit", (event) => {
    if (event.defaultPrevented) return; // htmx sends it.
    if (event.submitter?.matches(".save-note")) {
      event.preventDefault();
      unsaved = true;
      htmx.trigger(note, "save");
    } else if (sent !== null) {
      // Done and Move send the note too: they wait their turn, or the older text could land after it.
      // Snooze and the star do not send it, but would leave before it is saved.
      event.preventDefault();
      held = event.submitter;
    } else if (event.target === note.form) {
      unsaved = false;
    }
  });
  // A phone may never come back to a page it hides.
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && unsaved) htmx.trigger(note, "save");
  });
  window.addEventListener("beforeunload", (event) => {
    if (unsaved) event.preventDefault();
  });
}

// Keyboard shortcuts (listed in base.html). Each clicks what the page shows, so it does what a click
// does, note included. Keys are matched as typed, whatever the keyboard's layout.
const shortcuts = document.querySelector("[popovertarget=shortcuts]");
if (shortcuts) {
  shortcuts.hidden = false;
  const clicks = {
    o: ".title, [data-open]",
    d: ".done, #feedback-form button:is([value=read], [value=unread])",
    s: ".countdown button",
    f: ".star button",
    // One at a time: Skip, and back to the item before.
    j: ".next",
    k: ".previous :is(button, a)",
  };
  let last = null; // The card j and k go on from.
  const focus = (card) => {
    card?.querySelector(".title").focus({ preventScroll: true });
    card?.scrollIntoView({ block: "nearest" }); // All of it, not its title alone.
  };
  // The card to go to when this one leaves: the next one still there, else the previous one.
  const after = (card) => {
    const cards = [...document.querySelectorAll(".card")].filter((c) => c === card || !c.querySelector(".undo"));
    const at = cards.indexOf(card);
    return cards[at + 1] ?? cards[at - 1];
  };
  document.addEventListener("focusin", (event) => {
    last = event.target.closest(".card") ?? last;
  });
  // An archived card is removed once Undo has had its time.
  document.addEventListener("htmx:beforeSwap", ({ target }) => {
    if (target !== last) return;
    last = target.previousElementSibling;
    if (target.contains(document.activeElement)) focus(after(target));
  });
  document.addEventListener("keydown", (event) => {
    const { key } = event;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.target.closest("input, select, textarea") || document.querySelector(":popover-open, .menu[open]")) return;
    const cards = [...document.querySelectorAll(".card")];
    if (cards.length && (key === "j" || key === "k")) {
      focus(cards[cards.indexOf(last) + (key === "j" ? 1 : -1)]);
    } else if (event.repeat) {
      // A key held down must not go through the whole list.
    } else if (key === "?") {
      shortcuts.click();
    } else if (key === "/") {
      const search = document.querySelector("main input[type=search]");
      if (!search) return;
      event.preventDefault(); // Or the box gets the slash.
      search.focus();
      search.setSelectionRange(search.value.length, search.value.length);
    } else if (Object.hasOwn(clicks, key)) {
      // On a list, only the card whose focus shows.
      const card = document.querySelector(".card:has(:focus-visible)");
      const button = (card ?? document.querySelector("main:has(> :is(.item, .one))"))?.querySelector(clicks[key]);
      if (!button?.checkVisibility({ visibilityProperty: true })) return;
      focus(card); // The button may be about to go.
      button.click();
      if (card && button.name === "reason") focus(after(card));
    }
  });
}

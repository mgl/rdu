"use strict";

// Names of the numbers in `Kind`, in src/web.rs.
const KINDS = ["Binaries", "Source code", "Archives", "Documents and data", "Media", "Other"];

// Pixels a tile needs to be worth drawing, and a folder to show its contents.
const TILE_AREA = 170;
const OPEN_WIDTH = 92;
const OPEN_HEIGHT = 72;
const TITLE = 24;
const GAP = 2;

const $ = (id) => document.getElementById(id);

/** Answers from rdu. The names in them come from the disk: never use them as HTML. */
const source = window.source ?? (async (what, parameters) => {
  const response = await fetch(`${what}?${new URLSearchParams(parameters)}`);
  if (!response.ok) throw new Error(await response.text());
  return response.json();
});

let view; // The current folder, as sent by rdu.
let largest; // The largest files below it, once asked for.
let apparent = null; // Until chosen here, what the command line says.
let kind = null; // The only type of file to show.
let picked = null; // The selected file.
let requests = 0;

// ---------------------------------------------------------------- Formatting

function size(bytes) {
  const [base, units] = view.si
    ? [1000, ["B", "kB", "MB", "GB", "TB", "PB"]]
    : [1024, ["B", "KiB", "MiB", "GiB", "TiB", "PiB"]];
  let unit = 0;
  while (Math.abs(bytes) >= base && unit < units.length - 1) {
    bytes /= base;
    unit++;
  }
  return `${unit ? bytes.toFixed(1) : bytes} ${units[unit]}`;
}

function share(part, whole) {
  const percent = whole > 0 ? (part / whole) * 100 : 0;
  return percent >= 10 ? `${Math.round(percent)}%` : percent >= 0.1 ? `${percent.toFixed(1)}%` : "<0.1%";
}

const count = (number, noun) => `${number.toLocaleString("en-US")} ${noun}${number === 1 ? "" : "s"}`;
const isFolder = (entry) => entry.id !== undefined;
const label = (entry) => (isFolder(entry) ? `${entry.name}/` : entry.name);

/** The bytes of an entry that the type filter keeps. */
function shown(entry) {
  if (kind === null) return entry.size;
  return isFolder(entry) ? entry.kinds[kind] : entry.kind === kind ? entry.size : 0;
}

function describe(entry) {
  return isFolder(entry)
    ? count(entry.items, "item")
    : `${KINDS[entry.kind]}, modified ${new Date(entry.mtime * 1000).toLocaleDateString(undefined, { dateStyle: "medium" })}`;
}

function mainKind(entry) {
  return isFolder(entry) ? entry.kinds.indexOf(Math.max(...entry.kinds)) : entry.kind;
}

function element(tag, className = "", ...children) {
  const node = document.createElement(tag);
  node.className = className;
  node.append(...children);
  return node;
}

function press(id, on) {
  $(id).setAttribute("aria-pressed", on);
}

// ---------------------------------------------------------------- Navigation

/** Shows a folder. `from` is the tile it grows out of. */
async function open(id, { from = null, pick = null, remember = true } = {}) {
  const request = ++requests;
  const { clientWidth, clientHeight } = $("map");
  const parameters = { id, tiles: Math.round((clientWidth * clientHeight) / TILE_AREA) };
  if (apparent !== null) parameters.apparent = apparent;
  if (kind !== null) parameters.kind = kind;
  let answer;
  try {
    answer = await source("view", parameters);
  } catch (error) {
    fail(error);
    return;
  }
  if (request !== requests) return; // Something else was asked for meanwhile.
  const same = view?.dir.id === answer.dir.id;
  const left = view?.dir.id;
  view = answer;
  apparent = view.apparent;
  picked = pick;
  largest = null;
  if (remember && !same) history.pushState({ id }, "");
  $("warning").hidden = !view.incomplete;
  $("warning").textContent = "Some folders could not be read, so these totals are too low.";
  drawHeader();
  drawMap(same ? null : from);
  await drawList(left);
}

function fail(error) {
  $("warning").hidden = false;
  $("warning").textContent = error instanceof TypeError
    ? "rdu is no longer running. Start it again with rdu --web."
    : `rdu could not answer: ${error.message}`;
}

const goUp = () => view?.up != null && open(view.up);

function choose(entry, from = null) {
  if (isFolder(entry)) {
    open(entry.id, { from });
  } else if (entry.folder !== undefined && entry.folder !== view.dir.id) {
    setTab("folder");
    open(entry.folder, { pick: entry });
  } else {
    picked = entry;
    highlight();
    drawDetail();
  }
}

// ---------------------------------------------------------------- Header

function drawHeader() {
  const { dir, crumbs } = view;
  $("up").disabled = view.up == null;
  $("path").replaceChildren(...crumbs.flatMap((crumb, index) => {
    const button = element("button", "", crumb.name);
    button.onclick = () => open(crumb.id);
    return index && !crumbs[index - 1].name.endsWith("/") ? [element("i", "", "/"), button] : [button];
  }));
  document.title = `${crumbs.at(-1).name} – rdu`;
  $("total").replaceChildren(element("b", "", size(dir.size)), element("small", "", count(dir.items, "item")));

  const bar = kindBar(dir.kinds, dir.size);
  const buttons = KINDS.map((name, index) => {
    const button = element("button", "", name, element("small", "", size(dir.kinds[index])));
    button.style.setProperty("--kind", `var(--kind-${index})`);
    button.setAttribute("aria-pressed", kind === index);
    button.onclick = () => {
      kind = kind === index ? null : index;
      open(view.dir.id).then(() => $("kinds").children[index + 1].focus());
    };
    return button;
  });
  for (const [index, part] of [...bar.children].entries()) part.classList.toggle("off", kind !== null && +part.dataset.kind !== kind);
  for (const [index, button] of buttons.entries()) button.classList.toggle("off", kind !== null && kind !== index);
  $("kinds").replaceChildren(bar, ...buttons);
}

function kindBar(kinds, whole) {
  const bar = element("div", "bar");
  kinds.forEach((bytes, index) => {
    if (bytes / whole < 0.003) return;
    const part = element("i");
    part.dataset.kind = index;
    part.style.width = `${(bytes / whole) * 100}%`;
    part.style.setProperty("--kind", `var(--kind-${index})`);
    bar.append(part);
  });
  return bar;
}

// ---------------------------------------------------------------- Treemap

/** Squarified treemap: calls `place` with the rectangle of each item. */
function squarify(items, { x, y, w, h }, place) {
  const total = items.reduce((sum, item) => sum + item.size, 0);
  if (total <= 0 || w <= 0 || h <= 0) return;
  const scale = (w * h) / total;
  let start = 0;
  while (start < items.length) {
    const side = Math.min(w, h);
    const largestArea = items[start].size * scale;
    let end = start;
    let area = 0;
    let worst = Infinity;
    for (; end < items.length; end++) {
      const next = items[end].size * scale;
      const sum = area + next;
      const ratio = Math.max((side * side * largestArea) / (sum * sum), (sum * sum) / (side * side * next));
      if (ratio > worst) break;
      worst = ratio;
      area = sum;
    }
    const depth = area / side;
    let offset = 0;
    for (const item of items.slice(start, end)) {
      const length = (item.size * scale) / depth;
      place(item, w >= h ? { x, y: y + offset, w: depth, h: length } : { x: x + offset, y, w: length, h: depth });
      offset += length;
    }
    if (w >= h) {
      x += depth;
      w -= depth;
    } else {
      y += depth;
      h -= depth;
    }
    start = end;
  }
}

/** Shortens a name: at its end, but in its middle for a file, to keep its extension. */
function shorten(name, width) {
  const room = Math.max(2, Math.floor(width / 7));
  if (name.length <= room) return name;
  const tail = name.endsWith("/") ? 1 : Math.min(7, Math.floor(room / 3));
  return `${name.slice(0, Math.max(1, room - tail - 1))}…${name.slice(name.length - tail)}`;
}

function drawMap(from) {
  const map = $("map");
  const layer = element("div", "layer");
  const smallest = (view.dir.size * TILE_AREA) / (map.clientWidth * map.clientHeight);

  function fill(folder, box, depth) {
    const items = folder.children.filter((child) => child.size > 0 && child.size >= smallest);
    const hidden = folder.children.filter((child) => child.size > 0 && child.size < smallest);
    const rest = {
      size: hidden.reduce((sum, child) => sum + child.size, folder.rest?.size ?? 0),
      count: hidden.length + (folder.rest?.count ?? 0),
    };
    if (rest.size > 0) items.push(rest);
    items.sort((a, b) => b.size - a.size);
    squarify(items, box, (entry, tile) => draw(entry, tile, depth));
  }

  function draw(entry, { x, y, w, h }, depth) {
    const node = element("div", "tile");
    Object.assign(node.style, { left: `${x}px`, top: `${y}px`, width: `${Math.max(w - GAP, 1)}px`, height: `${Math.max(h - GAP, 1)}px` });
    node.entry = entry;
    layer.append(node);
    const isRest = entry.count !== undefined;
    const isOpen = entry.children?.length > 0 && w > OPEN_WIDTH && h > OPEN_HEIGHT;
    if (isRest) {
      node.classList.add("rest");
    } else {
      node.style.setProperty("--kind", `var(--kind-${kind !== null && shown(entry) ? kind : mainKind(entry)})`);
      node.classList.toggle("folder", isFolder(entry));
      // With a type isolated, folders fade unless it is a good part of them.
      node.classList.toggle("off", kind !== null && shown(entry) < entry.size / 4);
    }
    if (w > 46 && h > 24) {
      const large = !isOpen && w > 170 && h > 90;
      node.classList.toggle("large", large);
      const text = isRest ? `${entry.count.toLocaleString("en-US")} smaller` : label(entry);
      const showSize = isOpen ? w > 150 : h > 42 && w > 72;
      const room = w - (isOpen && showSize ? 90 : 14);
      node.append(element("b", "", shorten(text, large ? room * 0.78 : room)));
      if (showSize) node.append(element("span", "", size(entry.size)));
    } else {
      node.style.padding = 0;
    }
    if (isOpen) {
      node.classList.add("open");
      node.classList.toggle("odd", depth % 2 === 1);
      fill(entry, { x: x + 4, y: y + TITLE, w: w - 8 - GAP + 2, h: h - TITLE - 4 }, depth + 1);
    }
  }

  fill(view.dir, { x: 0, y: 0, w: map.clientWidth + GAP, h: map.clientHeight + GAP }, 0);
  if (!layer.childElementCount) layer.append(element("p", "", "This folder is empty."));

  const old = map.querySelector(".layer");
  map.append(layer);
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (from && old && !still) {
    const { offsetLeft: x, offsetTop: y, offsetWidth: w, offsetHeight: h } = from;
    const start = `translate(${x}px, ${y}px) scale(${w / map.clientWidth}, ${h / map.clientHeight})`;
    layer.animate([{ transform: start, opacity: 0.3 }, { transform: "none", opacity: 1 }], { duration: 220, easing: "cubic-bezier(.2, .8, .2, 1)" })
      .finished.finally(() => old.remove());
  } else {
    old?.remove();
  }
  for (const other of map.querySelectorAll(":scope > p")) other.remove();
  hideTip();
}

// ---------------------------------------------------------------- List

const tab = () => ($("show-largest").getAttribute("aria-pressed") === "true" ? "largest" : "folder");

function setTab(name) {
  press("show-folder", name === "folder");
  press("show-largest", name === "largest");
}

/** Lists the folder or its largest files. `focus` is the folder just left. */
async function drawList(focus) {
  let entries = view.dir.children;
  let rest = view.dir.rest;
  if (tab() === "largest") {
    if (!largest) {
      const parameters = { id: view.dir.id, apparent };
      if (kind !== null) parameters.kind = kind;
      const asked = view;
      try {
        const answer = await source("largest", parameters);
        if (asked !== view) return;
        largest = answer;
      } catch (error) {
        fail(error);
        return;
      }
    }
    entries = largest;
    rest = null;
  }
  entries = entries.filter((entry) => kind === null || shown(entry) > 0).sort((a, b) => shown(b) - shown(a));
  const biggest = Math.max(1, ...entries.map(shown));
  const whole = kind === null ? view.dir.size : view.dir.kinds[kind];

  const rows = entries.slice(0, 200).map((entry) => {
    const button = element("button", isFolder(entry) ? "folder" : "", element("b", "", label(entry)), element("span", "", size(shown(entry))));
    button.entry = entry;
    button.title = label(entry);
    const kinds = KINDS.map((_, index) => (kind !== null && index !== kind ? 0 : isFolder(entry) ? entry.kinds[index] : index === entry.kind ? entry.size : 0));
    button.append(kindBar(kinds, biggest), element("em", "", share(shown(entry), whole)));
    if (entry.folder !== undefined) button.append(element("small", "", entry.below || "in this folder"));
    return element("li", "", button);
  });
  if (!rows.length) rows.push(element("p", "", kind === null ? "Nothing here." : `No ${KINDS[kind].toLowerCase()} here.`));
  const hidden = Math.max(entries.length - 200, 0) + (kind === null ? rest?.count ?? 0 : 0);
  if (hidden) rows.push(element("p", "", `and ${count(hidden, "smaller item")}`));
  $("list").replaceChildren(...rows);
  $("list").scrollTop = 0;
  highlight();
  drawDetail();

  // Keep the keyboard where the user was working.
  const buttons = [...$("list").querySelectorAll("button")];
  if (document.activeElement === document.body) {
    const previous = buttons.find(({ entry }) => entry.id === focus || (focus && entry.id?.startsWith(`${focus}.`)) || (entry.id && focus?.startsWith(`${entry.id}.`)));
    (previous ?? buttons[0])?.focus({ focusVisible: false });
  }
}

/** Finds an entry by identity, or a file by name: each answer has new objects. */
const matches = (a, b) => a === b || (a && b && !isFolder(a) && !isFolder(b) && a.name === b.name && a.count === undefined
  && b.count === undefined && (a.folder ?? view.dir.id) === (b.folder ?? view.dir.id) && a.size === b.size);

function highlight(hovered = null) {
  for (const node of document.querySelectorAll(".tile, #list button")) {
    node.classList.toggle("hot", hovered !== null && matches(node.entry, hovered));
    node.classList.toggle("picked", picked !== null && matches(node.entry, picked));
  }
}

function pathTo(entry) {
  const names = [...view.crumbs.map((crumb) => crumb.name), entry.below, entry.name];
  return names.filter(Boolean).join("/").replace(/^\/\//, "/");
}

function drawDetail() {
  $("detail").hidden = !picked;
  if (!picked) return;
  const [name, about, path] = $("detail").children;
  const here = picked.folder === view.dir.id ? { ...picked, below: "" } : picked;
  name.textContent = `${picked.name} – ${size(picked.size)}`;
  about.textContent = describe(picked);
  path.textContent = pathTo(here);
  $("copy").textContent = "Copy path";
}

// ---------------------------------------------------------------- Events

function hideTip() {
  $("tip").hidden = true;
}

function showTip(entry, event) {
  const tip = $("tip");
  const [name, amount, about] = tip.children;
  const isRest = entry.count !== undefined;
  name.textContent = isRest ? count(entry.count, "smaller item") : label(entry);
  amount.textContent = `${size(entry.size)}, ${share(entry.size, view.dir.size)} of this folder`;
  about.textContent = isRest ? "Too small to draw. Open the folder to see them." : describe(entry);
  tip.hidden = false;
  const { offsetWidth: w, offsetHeight: h } = tip;
  tip.style.left = `${Math.min(event.clientX + 14, innerWidth - w - 8)}px`;
  tip.style.top = `${event.clientY + 20 + h > innerHeight ? event.clientY - h - 12 : event.clientY + 20}px`;
}

$("map").addEventListener("pointermove", (event) => {
  const tile = event.target.closest(".tile");
  if (event.pointerType === "touch" || !tile) return hideTip();
  if (!tile.classList.contains("hot")) highlight(tile.entry);
  showTip(tile.entry, event);
});
$("map").addEventListener("pointerleave", () => {
  hideTip();
  if (view) highlight();
});
$("map").addEventListener("click", (event) => {
  const tile = event.target.closest(".tile");
  if (tile?.entry.count === undefined && tile) {
    if (!isFolder(tile.entry) && !view.dir.children.includes(tile.entry)) {
      // A file further down: open the folder around it, with the file selected.
      const parent = [...document.querySelectorAll(".tile.open")].findLast(({ entry }) => entry.children.includes(tile.entry));
      open(parent.entry.id, { from: parent, pick: tile.entry });
    } else {
      choose(tile.entry, tile);
    }
  }
});

$("list").addEventListener("click", (event) => {
  const button = event.target.closest("button");
  if (button) choose(button.entry, [...document.querySelectorAll(".tile")].find(({ entry }) => entry === button.entry));
});
$("list").addEventListener("pointerover", (event) => highlight(event.target.closest("button")?.entry ?? null));
$("list").addEventListener("focusin", (event) => highlight(event.target.entry ?? null));
$("list").addEventListener("pointerleave", () => view && highlight());

addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey || !view) return;
  const buttons = [...$("list").querySelectorAll("button")];
  const at = buttons.indexOf(document.activeElement);
  const move = (index) => buttons[Math.max(0, Math.min(index, buttons.length - 1))]?.focus();
  const actions = {
    ArrowDown: () => move(at + 1),
    ArrowUp: () => move(at - 1),
    Home: () => move(0),
    End: () => move(buttons.length - 1),
    ArrowRight: () => buttons[at]?.click(),
    ArrowLeft: goUp,
    Backspace: goUp,
    Escape: () => {
      picked = null;
      highlight();
      drawDetail();
    },
  };
  if (!Object.hasOwn(actions, event.key)) return;
  event.preventDefault();
  actions[event.key]();
});

$("up").onclick = goUp;
for (const name of ["folder", "largest"]) {
  $(`show-${name}`).onclick = () => {
    setTab(name);
    drawList();
  };
}
for (const [name, value] of [["usage", false], ["apparent", true]]) {
  $(`show-${name}`).onclick = async () => {
    apparent = value;
    showSizes();
    await open(view.dir.id);
  };
}
function showSizes() {
  press("show-usage", !apparent);
  press("show-apparent", !!apparent);
}
$("copy").onclick = async () => {
  try {
    const path = $("detail").querySelector("code").textContent;
    // A line break in a name must not run anything when pasted in a shell.
    const unsafe = /[\u0000-\u001f\u007f]/.test(path);
    await navigator.clipboard.writeText(unsafe ? `'${path.replaceAll("'", "'\\''")}'` : path);
    $("copy").textContent = "Copied";
  } catch {
    $("copy").textContent = "Select the path to copy it";
  }
};
addEventListener("popstate", (event) => open(event.state?.id ?? "", { remember: false }));

let resizing;
const resized = new ResizeObserver(() => {
  clearTimeout(resizing);
  resizing = setTimeout(() => view && drawMap(null), 80);
});

setTab("folder");
showSizes();
const start = history.state?.id ?? "";
history.replaceState({ id: start }, "");
open(start, { remember: false }).then(() => {
  showSizes();
  resized.observe($("map"));
});

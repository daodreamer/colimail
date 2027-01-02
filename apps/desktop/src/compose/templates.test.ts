import { mockConvertFileSrc } from "@tauri-apps/api/mocks";
import { Editor } from "@tiptap/core";
import { GapCursor } from "@tiptap/pm/gapcursor";
import { CellSelection } from "@tiptap/pm/tables";
import { afterEach, beforeEach, expect, test } from "vitest";

import { extensions } from "./extensions";
import { digest } from "./signature";
import { insertTemplate, selectedText } from "./templates";

const ID = "0123456789abcdef0123456789abcdef";
const SIGNATURE = `<div data-signature="${digest("<p>Ann</p>")}"><p>Ann</p></div>`;
const QUOTE = "<p>Bo wrote:</p><blockquote><p>One</p><p>Two words</p></blockquote>";
let editor: Editor;

/** `from` and `to` are after and before the first place where the text has these words. */
function open(html: string, from?: string, to = from) {
  editor?.destroy();
  editor = new Editor({
    element: document.createElement("div"),
    extensions,
    injectCSS: false,
    content: html,
    parseOptions: { preserveWhitespace: "full" },
  });
  if (from !== undefined && to !== undefined) {
    editor.commands.setTextSelection({ from: placeOf(from), to: placeOf(to) });
  }
}
function placeOf(words: string): number {
  const [before = "", after = ""] = words.split("|");
  let place = -1;
  editor.state.doc.descendants((node, pos) => {
    const index = node.isTextblock ? node.textContent.indexOf(before + after) : -1;
    if (index >= 0 && place < 0) {
      place = pos + 1 + index + before.length;
    }
  });
  expect(place).toBeGreaterThan(0);
  return place;
}
const insert = (html: string) => {
  const before = editor.getHTML();
  insertTemplate(editor, html);
  const after = editor.getHTML();
  editor.state.doc.check();
  // It is one step.
  editor.commands.undo();
  expect(editor.getHTML()).toBe(before);
  editor.commands.redo();
  expect(editor.getHTML()).toBe(after);
  return after;
};
const LINES = "<p>A</p><p><strong>B</strong></p>";

beforeEach(() => mockConvertFileSrc("windows"));
afterEach(() => editor.destroy());

test("a line goes into the text, and several lines between its parts", () => {
  open("<p>Hello world</p>", "Hello |world");
  expect(insert("<p>dear <em>big</em> </p>")).toBe("<p>Hello dear <em>big</em> world</p>");
  open("<p>Hello world</p>", "Hello |world");
  expect(insert(LINES)).toBe(`<p>Hello </p>${LINES}<p>world</p>`);
  open("<p>Hello</p><p>world</p>", "Hello|");
  expect(insert(LINES)).toBe(`<p>Hello</p>${LINES}<p>world</p>`);
  open("<p>Hello</p>", "|Hello");
  expect(insert(LINES)).toBe(`${LINES}<p>Hello</p>`);
  // An empty line is used.
  open("<p>Hello</p><p></p><p>world</p>");
  editor.commands.setTextSelection(8);
  expect(insert("<h1>A</h1>")).toBe("<p>Hello</p><h1>A</h1><p>world</p>");
});

test("the cursor is behind the template, and what is typed then is another step", () => {
  open("<p></p>");
  insertTemplate(editor, LINES);
  editor.view.dispatch(editor.state.tr.insertText("!"));
  expect(editor.getHTML()).toBe("<p>A</p><p><strong>B!</strong></p>");
  editor.commands.undo();
  expect(editor.getHTML()).toBe(LINES);
  editor.commands.undo();
  expect(editor.getHTML()).toBe("<p></p>");
});

test("what was typed just before stays when the template is undone", () => {
  open("<p></p>");
  editor.view.dispatch(editor.state.tr.insertText("Hi "));
  insertTemplate(editor, "<p>Ann</p>");
  expect(editor.getHTML()).toBe("<p>Hi Ann</p>");
  editor.commands.undo();
  expect(editor.getHTML()).toBe("<p>Hi </p>");
});

test("the template takes the place of what is selected", () => {
  open("<p>Hello big world</p>", "Hello |big", "big| world");
  expect(insert("<p>A</p>")).toBe("<p>Hello A world</p>");
  open("<p>One</p><p>Two</p><p>Three</p>", "O|ne", "T|hree");
  expect(insert(LINES)).toBe(`<p>O</p>${LINES}<p>hree</p>`);
  open("<p>One</p><p>Two</p>");
  editor.commands.selectAll();
  expect(insert(LINES)).toBe(LINES);
  open(`<p>a<img src="cid:${ID}">b</p>`);
  editor.commands.setNodeSelection(2);
  expect(insert("<p>A</p>")).toBe("<p>aAb</p>");
});

test("a signature stays as it is, wherever the cursor is", () => {
  for (const [html, from, to] of [
    [`<p></p>${SIGNATURE}`, "A|nn", "A|nn"],
    [`<p></p>${SIGNATURE}`, "|Ann", "Ann|"],
  ] as const) {
    open(html, from, to);
    expect(insert(LINES)).toBe(`<p></p>${LINES}${SIGNATURE}`);
  }
  open(`<p></p>${SIGNATURE}`);
  editor.commands.setTextSelection(1);
  expect(insert(LINES)).toBe(`${LINES}${SIGNATURE}`);
  open(`<p>Hi</p>${SIGNATURE}`, "H|i", "An|n");
  expect(insert("<p>A</p>")).toBe(`<p>HA</p>${SIGNATURE}`);
  open(`<p>Hi</p>${SIGNATURE}${QUOTE}`);
  editor.commands.selectAll();
  expect(insert(LINES)).toBe(`${LINES}${SIGNATURE}${QUOTE}`);
  // A click below the text puts the cursor there, where there is no line yet.
  open(`<p>Hi</p>${SIGNATURE}`);
  const { doc, tr } = editor.state;
  editor.view.dispatch(tr.setSelection(new GapCursor(doc.resolve(doc.content.size))));
  expect(insert("<p>A</p>")).toBe(`<p>Hi</p>${SIGNATURE}<p>A</p>`);
  // From the signature into what is below it.
  open(`<p>Hi</p>${SIGNATURE}<p>Below</p>`, "An|n", "Bel|ow");
  expect(insert("<p>A</p>")).toBe(`<p>Hi</p>${SIGNATURE}<p>Aow</p>`);
});

test("a template is not a part of what is quoted", () => {
  open(QUOTE, "Two| words");
  expect(insert("<p>A</p>")).toBe(
    "<p>Bo wrote:</p><blockquote><p>One</p><p>Two</p></blockquote><p>A</p>" +
      "<blockquote><p> words</p></blockquote>",
  );
  open(QUOTE, "One|");
  expect(insert(LINES)).toBe(
    `<p>Bo wrote:</p><blockquote><p>One</p></blockquote>${LINES}<blockquote><p>Two words</p></blockquote>`,
  );
  open(QUOTE, "|One");
  expect(insert(LINES)).toBe(QUOTE.replace("<blockquote>", `${LINES}<blockquote>`));
  open(QUOTE, "words|");
  expect(insert(LINES)).toBe(`${QUOTE}${LINES}`);
  // A quotation in another one, with a list.
  open("<blockquote><p>a</p><blockquote><ul><li><p>bc</p></li></ul></blockquote></blockquote>", "b|c");
  expect(insert("<p>A</p>")).toBe(
    "<blockquote><p>a</p><blockquote><ul><li><p>b</p></li></ul></blockquote></blockquote><p>A</p>" +
      "<blockquote><blockquote><ul><li><p>c</p></li></ul></blockquote></blockquote>",
  );
  // A table cannot be divided.
  const table = "<blockquote><table><tbody><tr><td><p>ab</p></td></tr></tbody></table></blockquote>";
  open(table, "a|b");
  const after = insert("<p>A</p>");
  expect(after.indexOf("<p>A</p>")).toBe(after.indexOf("</blockquote>") + "</blockquote>".length);
  expect(after).toContain(">ab<");
});

test("lists, tables and code can have a template in them", () => {
  open("<ul><li><p>ab</p></li></ul>", "a|b");
  expect(insert(LINES)).toBe(`<ul><li><p>a</p>${LINES}<p>b</p></li></ul>`);
  open("<ul><li><p>ab</p></li></ul>", "|ab");
  expect(insert("<h1>A</h1>")).toBe("<ul><li><p>ab</p><h1>A</h1></li></ul>");
  open("<pre><code>ab</code></pre>", "a|b");
  expect(insert(LINES)).toBe("<pre><code>aA\nBb</code></pre>");
  const table = "<table><tbody><tr><td><p>a</p></td><td><p>b</p></td></tr></tbody></table>";
  open(table);
  editor.view.dispatch(editor.state.tr.setSelection(CellSelection.create(editor.state.doc, 2, 7)));
  insert("<p>A</p>");
  expect(editor.getText().trim()).toBe("A");
  // There is a line to go on below a table.
  open("<p></p>");
  expect(insert(table)).toMatch(/<\/table><p><\/p>$/);
});

test("nothing dangerous gets into a message, and no signature or picture", () => {
  open("<p></p>");
  const html = insert(
    `<script>alert(1)</script><style>p{color:red}</style><p onclick="x()" style="position:fixed">a` +
      `<a href="javascript:x()">b</a><img src="https://x.example/p" onerror="x()"><img src="cid:${ID}"></p>` +
      `<form><p>c</p></form>${SIGNATURE}`,
  );
  expect(html).toBe("<p>ab</p><p>c</p><p>Ann</p>");
  // There is nothing in it.
  for (const empty of ["", "<p></p>", "<p></p><p></p>"]) {
    open("<p>x</p>", "x|");
    insertTemplate(editor, empty);
    expect(editor.getHTML()).toBe("<p>x</p>");
  }
});

test("what is selected becomes a text of its own", () => {
  const kept = (from: string, to: string) => {
    editor.commands.setTextSelection({ from: placeOf(from), to: placeOf(to) });
    return selectedText(editor.state);
  };
  open(`<p>Hello <strong>big</strong> world</p><ul><li><p>One</p></li><li><p>Two</p></li></ul>${QUOTE.replace("One", "Uno")}`);
  expect(selectedText(editor.state)).toBeNull();
  expect(kept("Hello| big", "wo|rld")?.html).toBe("<p> <strong>big</strong> wo</p>");
  expect(kept("world|", "On|e")?.html).toBe("<ul><li><p>On</p></li></ul>");
  expect(kept("O|ne", "Tw|o words")).toMatchObject({ pictures: 0 });
  // Two items need their list, but the words of a quotation can be without it.
  editor.commands.setTextSelection({ from: placeOf("O|ne"), to: placeOf("One|") + 5 });
  expect(selectedText(editor.state)?.html).toMatch(/^<ul><li><p>ne<\/p><\/li><li>/);
  expect(kept("Un|o", "Uno|")?.html).toBe("<p>o</p>");
  expect(kept("U|no", "Two| words")?.html).toBe("<p>no</p><p>Two</p>");
});

test("pictures leave nothing behind, and alone they are no template", () => {
  const picture = `<img src="cid:${ID}" alt="dot" width="60">`;
  const table = (cell: string) => `<table><tbody><tr><td><p>${cell}</p></td></tr></tbody></table>`;
  const all = (html: string) => {
    open(html);
    editor.commands.selectAll();
    return selectedText(editor.state);
  };
  const mixed = all(`<p>a${picture}b</p><ul><li><p>${picture}c</p></li></ul>${table(`d${picture}`)}<p>${picture}</p>`);
  expect(mixed?.pictures).toBe(4);
  expect(mixed?.html).not.toMatch(/<img|cid:|dot/);
  expect(mixed?.html).toMatch(/^<p>ab<\/p><ul><li><p>c<\/p><\/li><\/ul><table>.*d.*<\/table>$/);
  for (const only of [
    `<p>${picture}</p>`,
    `<p>${picture} ${picture}</p><p></p>`,
    `<p>${picture}</p>${SIGNATURE}`,
    `<blockquote><p>${picture}</p></blockquote>`,
    `<p>${picture}</p><hr>`,
    table(picture),
  ]) {
    expect(all(only), only).toBeNull();
  }
  open(`<p>${picture}</p>`);
  editor.commands.setTextSelection({ from: 1, to: 2 });
  expect(selectedText(editor.state)).toBeNull();
  // Without pictures, they are something.
  expect(all("<hr>")?.html).toBe("<hr>");
  expect(all(table(""))?.html).toContain("<table>");
});

test("signatures and pictures are left out of a new template", () => {
  open(`<p>Hi<img src="cid:${ID}"></p>${SIGNATURE}`);
  editor.commands.selectAll();
  expect(selectedText(editor.state)).toEqual({ html: "<p>Hi</p>", pictures: 1 });
  // That is all that the user wants.
  editor.commands.setTextSelection({ from: placeOf("|Ann"), to: placeOf("Ann|") });
  expect(selectedText(editor.state)?.html).toBe("<p>Ann</p>");
  // The user has changed it, so it is their text.
  open(`<p>Hi</p>${SIGNATURE.replace("Ann<", "Anna<")}`);
  editor.commands.selectAll();
  expect(selectedText(editor.state)?.html).toBe("<p>Hi</p><p>Anna</p>");
  open(`<p>a<img src="cid:${ID}"></p>`);
  editor.commands.setNodeSelection(2);
  expect(selectedText(editor.state)).toBeNull();
});

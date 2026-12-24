import { Editor } from "@tiptap/core";
import { DOMParser as PMParser } from "@tiptap/pm/model";
import { afterEach, expect, test } from "vitest";

import { extensions } from "./extensions";
import { align, clearFormats, copiedMarks, indent, paint, showStacks, valueIn } from "./formats";
import { cleanPastedHtml } from "./paste";
import { stepSize } from "./sizes";

let editor: Editor;
const open = (content: string) => {
  editor = new Editor({ extensions, content, injectCSS: false, element: document.createElement("div") });
  return editor;
};
afterEach(() => editor?.destroy());

const FORMATTED =
  '<h1 style="text-align: right;">T</h1>' +
  '<p style="text-align: center; margin-left: 4em;">a<span style="font-family: &quot;Modern No. 20&quot;, serif;">b' +
  '<span style="font-size: 18px;"><span style="color: #c5221f;">c</span></span></span>' +
  '<span style="background-color: #fff2a8;">d</span></p>';
/** Browsers write colours and quotes in other ways. */
const same = (html: string) => {
  const page = new DOMParser().parseFromString(html, "text/html");
  return PMParser.fromSchema(editor.schema).parse(page.body).toJSON() as unknown;
};

test("formats are styles in the message, and come back from it", () => {
  open(FORMATTED);
  const html = editor.getHTML();
  for (const part of ["Modern No. 20", "serif", "18px", "text-align: center", "margin-left: 4em"]) {
    expect(html).toContain(part);
  }
  expect(html).not.toContain("data-");
  expect(same(html)).toEqual(editor.getJSON());
  expect(same(FORMATTED)).toEqual(editor.getJSON());
});

test("the editor can read its own elements again", () => {
  open(FORMATTED);
  const { dom, state } = editor.view;
  expect(dom.querySelector("[data-ink]")?.textContent).toBe("c");
  expect(dom.querySelector("[data-ink]")?.getAttribute("style")).toBeNull();
  const again = PMParser.fromSchema(editor.schema).parse(dom);
  expect(again.toJSON()).toEqual(state.doc.toJSON());
});

test("a draft keeps its look on the way to the server and back, and a web page does not", () => {
  open(FORMATTED);
  const doc = editor.getJSON();
  const draft = cleanPastedHtml(editor.getHTML(), () => false, true);
  expect(same(draft.html)).toEqual(doc);
  // The same for what was copied in the editor.
  const copied = `<div data-pm-slice="0 0 []">${editor.getHTML()}</div>`;
  expect(cleanPastedHtml(copied).html).toContain("Modern No. 20");
  expect(cleanPastedHtml(FORMATTED).html).toBe("<h1>T</h1><p>abcd</p>");
});

test("only what can be chosen is read from styles", () => {
  open("");
  for (const style of [
    "color: #123456",
    "color: url(https://x.example)",
    "background-color: black",
    "font-size: 2em",
    "font-size: 500px",
    'font-family: "a<b"',
    "font-family: serif",
    "position: fixed",
  ]) {
    const { html } = cleanPastedHtml(`<p><span style='${style}'>a</span></p>`, () => false, true);
    expect(html, style).toBe("<p>a</p>");
  }
  // Other programs use points.
  const { html } = cleanPastedHtml('<p><span style="font-size:12pt">a</span></p>', () => false, true);
  expect(html).toBe('<p><span style="font-size: 16px">a</span></p>');
});

test("paragraphs are aligned and indented, and lists have their own levels", () => {
  open("<p>a</p><p>b</p><ul><li><p>c</p></li><li><p>d</p></li></ul>");
  editor.commands.setTextSelection({ from: 1, to: 5 });
  align(editor, "center");
  indent(editor, 1);
  indent(editor, 1);
  expect(editor.getHTML().match(/text-align: center; ?margin-left: 4em/g)).toHaveLength(2);
  editor.commands.undo();
  editor.commands.undo();
  editor.commands.undo();
  expect(editor.getHTML()).not.toContain("style");
  for (let times = 0; times < 12; times += 1) {
    indent(editor, 1);
  }
  expect(editor.getHTML()).toContain("margin-left: 16em");
  // In the second item.
  editor.commands.setTextSelection(14);
  expect(editor.state.selection.$from.parent.textContent).toBe("d");
  indent(editor, 1);
  expect(editor.getHTML()).toContain("<li><p>c</p><ul><li><p>d</p></li></ul></li>");
});

test("clearing leaves the text, the links and nothing else", () => {
  open(`${FORMATTED}<p><strong>e</strong></p>`);
  editor.commands.selectAll();
  clearFormats(editor);
  expect(editor.getHTML()).toBe("<p>T</p><p>abcd</p><p>e</p>");
});

test("a value is only shown if it is the same in the whole selection", () => {
  open('<p>a<span style="font-size: 18px">bc</span></p>');
  const size = (from: number, to: number) => {
    editor.commands.setTextSelection({ from, to });
    return valueIn<number>(editor.state, "size", "size");
  };
  expect(size(1, 2)).toBeNull();
  expect(size(2, 4)).toBe(18);
  expect(size(1, 4)).toBeUndefined();
  expect(size(4, 4)).toBe(18);
});

test("copied formats replace those that were there, except for links", () => {
  open('<p><strong><span style="font-size: 18px">a</span></strong><a href="https://x.example/"><em>b</em></a></p>');
  editor.commands.setTextSelection({ from: 1, to: 2 });
  const marks = copiedMarks(editor.state);
  editor.commands.setTextSelection({ from: 2, to: 3 });
  paint(editor, marks);
  const html = editor.getHTML();
  expect(html).not.toContain("<em>");
  expect(html).toContain('href="https://x.example/"');
  editor.commands.setTextSelection({ from: 1, to: 3 });
  expect(valueIn(editor.state, "size", "size")).toBe(18);
  expect(editor.isActive("bold")).toBe(true);
});

test("on the screen, a font has the same replacements as in the message", () => {
  open('<p><span style="font-family: KaiTi, serif">a</span></p>');
  const element = editor.view.dom.querySelector<HTMLElement>("[data-font]");
  expect(element?.style.fontFamily).toMatch(/^"?KaiTi"?, serif$/);
  const font = { family: "KaiTi", chineseName: "楷体", kind: "serif", isChinese: true } as const;
  showStacks([{ ...font, stack: "KaiTi,'Kaiti SC',serif" }], editor);
  expect(element?.style.fontFamily).toContain("Kaiti SC");
});

test("the keys go through the sizes of the list", () => {
  expect([stepSize(14, 1), stepSize(14, -1), stepSize(15, 1), stepSize(15, -1)]).toEqual([16, 13, 16, 14]);
  expect([stepSize(72, 1), stepSize(10, -1)]).toEqual([72, 10]);
});

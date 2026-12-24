import { Editor } from "@tiptap/core";
import { DOMParser as PMParser } from "@tiptap/pm/model";
import { afterEach, expect, test } from "vitest";

import { extensions } from "./extensions";
import { align, clearFormats, copiedMarks, indent, paint, showStacks, valueIn } from "./formats";
import { inkOf, INKS, markerOf, MARKERS } from "./palette";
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

test("a draft and what is copied keep their look", () => {
  open(FORMATTED);
  const doc = editor.getJSON();
  const draft = cleanPastedHtml(editor.getHTML(), () => false, true);
  expect(same(draft.html)).toEqual(doc);
  // The same for what was copied in the editor.
  const copied = `<div data-pm-slice="0 0 []">${editor.getHTML()}</div>`;
  expect(cleanPastedHtml(copied).html).toContain("Modern No. 20");
  expect(same(cleanPastedHtml(FORMATTED).html)).toEqual(doc);
  // The CSP reports every style that the editor would have to parse.
  expect(cleanPastedHtml(FORMATTED).html).not.toContain("style");
});

test("only what can be chosen is read from styles", () => {
  open("");
  for (const style of [
    "color: #000000",
    "color: rgb(15, 23, 42)",
    "color: white",
    "color: inherit",
    "color: url(https://x.example)",
    "background-color: black",
    "background-color: rgb(255, 255, 255)",
    "background-color: rgba(255, 255, 0, 0.1)",
    "background-color: transparent",
    "font-size: 500px",
    'font-family: "a<b"',
    "font-family: serif",
    "position: fixed",
  ]) {
    const { html } = cleanPastedHtml(`<p><span style='${style}'>a</span></p>`, () => false, true);
    expect(html, style).toBe("<p>a</p>");
  }
  const size = (value: string) =>
    /data-size="(\d+)"/.exec(cleanPastedHtml(`<p style="font-size:20px"><b style="font-size:${value}">a</b></p>`).html)?.[1];
  expect(["12pt", "small", "x-large", "1.5em", "50%"].map(size)).toEqual(["16", "13", "24", "30", "10"]);
});

test("other colours become similar ones, which can be read in both themes", () => {
  expect(["#ff0000", "#800000", "rgb(0, 0, 255)", "#1f3864", "#00ff00", "#ffa500", "#808080"].map(inkOf)).toEqual(
    ["red", "red", "blue", "blue", "green", "gold", "gray"],
  );
  expect(["#ffff00", "#00ff00", "#00ffff", "#ffc0cb", "#f6f8fc", "#808080"].map(markerOf)).toEqual(
    ["yellow", "green", "teal", "pink", null, null],
  );
  for (const [name, value] of Object.entries(INKS)) {
    expect(inkOf(value)).toBe(name);
  }
  for (const [name, value] of Object.entries(MARKERS)) {
    expect(markerOf(value)).toBe(name);
  }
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

test("a pasted font is one that this computer has, under the name that all systems know", () => {
  open("");
  const paste = (names: string, isDraft = false) =>
    /data-font="([^"]*)" data-kind="([^"]*)"/
      .exec(cleanPastedHtml(`<p><span style='font-family:${names}'>a</span></p>`, () => false, isDraft).html)
      ?.slice(1)
      .join(", ");
  const font = (family: string, chineseName: string | null) =>
    ({ family, chineseName, kind: "serif", isChinese: false, stack: family }) as const;
  showStacks([font("SimSun", "宋体"), font("Georgia", null)], editor);
  expect(paste("宋体")).toBe("SimSun, serif");
  expect(paste('"Google Sans", georgia, serif')).toBe("Georgia, serif");
  expect(paste("system-ui, -apple-system")).toBeUndefined();
  // It may have been written on another computer.
  expect(paste('"Elsewhere Sans", Georgia', true)).toBe("Elsewhere Sans, sans-serif");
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

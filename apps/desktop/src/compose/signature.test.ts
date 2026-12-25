import { Editor } from "@tiptap/core";
import { afterEach, beforeEach, expect, test } from "vitest";

import { extensions } from "./extensions";
import { mentionsAttachment } from "./mentions";
import { digest, insertSignature, isBlank, replaceSignature, signed } from "./signature";

const ANN = '<p>Ann <strong>Lee</strong></p><p><a href="https://x.example/">x.example</a></p>';
const BO = "<p>Bo</p>";
let editor: Editor;
const open = (html: string) => {
  editor = new Editor({
    element: document.createElement("div"),
    extensions,
    injectCSS: false,
    content: html,
    parseOptions: { preserveWhitespace: "full" },
  });
};
const block = (html: string) => `<div data-signature="${digest(html)}">${html}</div>`;

beforeEach(() => open(signed("", ANN)));
afterEach(() => editor.destroy());

test("the digest is the same as in Rust", () => {
  expect(digest("")).toBe("811c9dc5");
  expect(digest("<p>Ann – 安</p>")).toBe("b0e272be");
});

test("a signature comes below the text, and is still known after it was saved", () => {
  expect(signed("", null)).toBe("");
  expect(editor.getHTML()).toBe(`<p></p>${block(ANN)}`);
  expect(isBlank(editor.state.doc)).toBe(true);
  const saved = editor.getHTML();
  editor.destroy();
  open(saved);
  expect(editor.getHTML()).toBe(saved);
  editor.commands.insertContentAt(1, "Hi");
  expect(isBlank(editor.state.doc)).toBe(false);
  editor.destroy();
  open(signed("<p>One</p>", ANN));
  expect(editor.getHTML()).toBe(`<p>One</p>${block(ANN)}`);
});

test("another account brings its own one", () => {
  editor.commands.insertContentAt(1, "Hi");
  replaceSignature(editor, ANN, BO, true);
  expect(editor.getHTML()).toBe(`<p>Hi</p>${block(BO)}`);
  // Undoing is only about what the user has written.
  editor.commands.undo();
  expect(editor.getHTML()).toBe(`<p></p>${block(BO)}`);
  replaceSignature(editor, BO, null, true);
  expect(editor.getHTML()).toBe("<p></p>");
  replaceSignature(editor, null, ANN, true);
  expect(editor.getHTML()).toBe(`<p></p>${block(ANN)}`);
});

test("what the user has done with it stays", () => {
  const end = editor.state.doc.content.size - 2;
  editor.commands.insertContentAt(end, "!");
  const changed = editor.getHTML();
  expect(changed).toContain("!");
  expect(isBlank(editor.state.doc)).toBe(false);
  replaceSignature(editor, ANN, BO, true);
  expect(editor.getHTML()).toBe(changed);
  // It was deleted.
  editor.commands.setContent("<p>Hi</p>");
  replaceSignature(editor, ANN, BO, true);
  expect(editor.getHTML()).toBe("<p>Hi</p>");
  // An older draft is not signed later.
  replaceSignature(editor, null, BO, false);
  expect(editor.getHTML()).toBe("<p>Hi</p>");
});

test("a text of which only the signature is left can lose it", () => {
  editor.commands.setContent(block(ANN));
  replaceSignature(editor, ANN, null, false);
  expect(editor.getHTML()).toBe("<p></p>");
});

test("a signature does not promise a file", () => {
  const promise = "<p>Please see the attached file.</p>";
  expect(mentionsAttachment("", promise)).toBe(true);
  expect(mentionsAttachment("", `<p>Hi</p>${block(promise)}`)).toBe(false);
});

test("the user can add a signature, once", () => {
  editor.destroy();
  open("<p>Hi</p>");
  insertSignature(editor, ANN);
  expect(editor.getHTML()).toBe(`<p>Hi</p>${block(ANN)}`);
  insertSignature(editor, ANN);
  expect(editor.getHTML()).toBe(`<p>Hi</p>${block(ANN)}`);
  // It was written again meanwhile.
  insertSignature(editor, BO);
  expect(editor.getHTML()).toBe(`<p>Hi</p>${block(BO)}`);
  editor.commands.undo();
  expect(editor.getText()).toBe("Hi");
});

test("adding a signature leaves alone what the user has written", () => {
  editor.commands.insertContentAt(5, "!");
  const changed = editor.getHTML();
  insertSignature(editor, BO);
  expect(editor.getHTML()).toBe(changed);
});

test("a signature that is added comes before the message that is quoted", () => {
  editor.destroy();
  const quote = "<p>Bo wrote:</p><blockquote><p>Old</p></blockquote>";
  open(`<p>One</p><p>Two</p>${quote}`);
  editor.commands.setTextSelection(7);
  insertSignature(editor, ANN);
  expect(editor.getHTML()).toBe(`<p>One</p><p>Two</p>${block(ANN)}${quote}`);
  editor.destroy();
  // Below the answer that is written under it.
  open(`${quote}<p>Answer</p>`);
  editor.commands.setTextSelection(editor.state.doc.content.size - 1);
  insertSignature(editor, ANN);
  expect(editor.getHTML()).toBe(`${quote}<p>Answer</p>${block(ANN)}`);
});

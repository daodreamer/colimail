import { readFileSync } from "node:fs";

import { expect, test, vi } from "vitest";

import { safeLink, typedLink } from "./links";
import { cleanPastedHtml, embeddedPictures, replaceEmbedded } from "./paste";

const clean = (html: string) => cleanPastedHtml(html).html;
const ID = "0123456789abcdef0123456789abcdef";

const WORD = `<html xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office">
<head><meta name=Generator content="Microsoft Word 15"><link rel=File-List href="file:///C:/x/filelist.xml">
<!--[if gte mso 9]><xml><o:OfficeDocumentSettings><o:AllowPNG/></o:OfficeDocumentSettings></xml><![endif]-->
<style><!-- p.MsoNormal {mso-style-parent:""; margin:0cm;} @font-face {font-family:"X"; src:url(https://evil.example/f)} --></style></head>
<body lang=ZH-CN style='tab-interval:21.0pt'><!--StartFragment-->
<h1><span lang=EN-US>Title<o:p></o:p></span></h1>
<p class=MsoNormal><b><span style='font-family:宋体;mso-ascii-font-family:Calibri'>重要</span></b><span style='font-family:宋体'>的事
情<span lang=EN-US><o:p></o:p></span></span></p>
<p class=MsoListParagraph style='margin-left:21.0pt;text-indent:-21.0pt;mso-list:l0 level1 lfo1'><![if !supportLists]><span lang=EN-US style='font-family:Wingdings'><span style='mso-list:Ignore'>l<span style='font:7.0pt "Times New Roman"'>&nbsp; </span></span></span><![endif]>One</p>
<p class=MsoListParagraph style='mso-list:l0 level2 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>1.<span>&nbsp;</span></span><![endif]>Inner</p>
<p class=MsoListParagraph style='mso-list:l0 level1 lfo1'><![if !supportLists]><span style='mso-list:Ignore'>l&nbsp;</span><![endif]>Two</p>
<p class=MsoNormal><span style='mso-hide:all;display:none'>secret</span>After</p>
<p class=MsoListParagraph style='mso-list:l1 level1 lfo2'><![if !supportLists]><span style='mso-list:Ignore'>3)&nbsp;</span><![endif]>Three</p>
<p class=MsoNormal><!--[if gte vml 1]><v:shape><v:imagedata src="file:///C:/x/image001.png"/></v:shape><![endif]--><![if !vml]><img width=100 height=80 src="file:///C:/x/image001.png" v:shapes="x"><![endif]></p>
<!--EndFragment--></body></html>`;

test("text from Word keeps its structure and loses its markup", () => {
  const { html, droppedPictures } = cleanPastedHtml(WORD);
  const flat = html.replace(/\s*\n\s*/g, "");
  expect(flat).toBe(
    '<h1>Title</h1><p><strong><span data-font="宋体" data-kind="sans-serif">重要</span></strong>' +
      '<span data-font="宋体" data-kind="sans-serif">的事情</span></p>' +
      "<ul><li><p>One</p><ol><li><p>Inner</p></li></ol></li><li><p>Two</p></li></ul>" +
      '<p>After</p><ol start="3"><li><p>Three</p></li></ol><p></p>',
  );
  expect(droppedPictures).toBe(1);
});

test("nothing that runs or loads is left", () => {
  const result = cleanPastedHtml(`
    <base href="https://evil.example/"><link rel="preconnect" href="https://evil.example">
    <script>alert(1)</script><style>@import "https://evil.example/x"</style>
    <p onclick="alert(1)" style="background:url(https://evil.example/b)" class="x" id="y">Text</p>
    <img src="https://evil.example/pixel.gif" width="1" height="1">
    <img src="https://evil.example/photo.jpg" srcset="https://evil.example/2x 2x" onerror="alert(1)">
    <picture><source srcset="https://evil.example/s"><img src="x"></picture>
    <iframe src="https://evil.example"></iframe><object data="https://evil.example"></object>
    <svg onload="alert(1)"><image href="https://evil.example/i"></image></svg>
    <video src="https://evil.example/v" poster="https://evil.example/p"></video>
    <form action="https://evil.example"><input value="x"><button>Go</button></form>
    <template><img src="https://evil.example/t"></template>
    <math><mtext><img src="https://evil.example/m"></mtext></math>`);
  expect(result.html).not.toMatch(/evil|<(script|style|img|svg|input|link|base)|on\w+=|style=/);
  expect(result.html).toContain("<p>Text</p>");
  // Without the pixel.
  expect(result.droppedPictures).toBe(2);
});

/** Everything that can be said about the look of something. */
const LOOK: Record<string, RegExp | undefined> = {
  "data-font": /^[\p{L}\p{N} _.&+()-]+$/u,
  "data-kind": /^(sans-serif|serif|monospace)$/,
  "data-size": /^\d{1,2}$/,
  "data-ink": /^[a-z]+$/,
  "data-marker": /^[a-z]+$/,
  "data-align": /^(center|right)$/,
  "data-indent": /^[1-8]$/,
};

test("no hostile sample leaves anything behind", () => {
  const samples = import.meta.glob<string>(
    "../../../../crates/mail-render/tests/samples/*/*.html",
    { query: "?raw", import: "default", eager: true },
  );
  expect(Object.keys(samples).length).toBeGreaterThan(70);
  for (const [name, sample] of Object.entries(samples)) {
    const page = new DOMParser().parseFromString(clean(sample), "text/html");
    for (const element of page.body.querySelectorAll("*")) {
      expect(element.localName, name).toMatch(
        /^(p|div|br|hr|h[123]|ul|ol|li|blockquote|pre|table|tbody|tr|td|th|a|strong|em|u|s|code|span)$/,
      );
      for (const { name: attribute, value } of element.attributes) {
        const look = LOOK[attribute];
        if (look) {
          expect(value, name).toMatch(look);
          continue;
        }
        expect(attribute, name).toMatch(/^(href|colspan|rowspan|start)$/);
        if (attribute === "href") {
          expect(safeLink(value), name).toBe(value);
        }
      }
    }
  }
});

test("links keep only safe addresses", () => {
  expect(
    clean(
      '<a href="https://example.com/a?b=1&amp;c" onclick="x">ok</a>' +
        '<a href="java\nscript:alert(1)">bad</a><a href="/relative">none</a>' +
        '<a href="data:text/html,x">data</a><a href="mailto:a@example.com">mail</a>',
    ),
  ).toBe(
    '<a href="https://example.com/a?b=1&amp;c">ok</a>badnonedata' +
      '<a href="mailto:a@example.com">mail</a>',
  );
  for (const bad of ["javascript:alert(1)", " JaVaScRiPt:x", "file:///c:/x", "http://", "x", ""]) {
    expect(safeLink(bad), bad).toBeNull();
  }
});

test("addresses of links can be typed without a scheme", () => {
  expect(typedLink("example.com/a")).toBe("https://example.com/a");
  expect(typedLink("例子.中国")).toBe("https://例子.中国");
  expect(typedLink("a@example.com")).toBe("mailto:a@example.com");
  expect(typedLink("localhost:8080")).toBe("https://localhost:8080");
  expect(typedLink(" http://example.com ")).toBe("http://example.com");
  for (const bad of ["", "word", "two words.com", "javascript:alert(1)", "tauri://localhost"]) {
    expect(typedLink(bad), bad).toBeNull();
  }
});

test("formats come from styles too, and Google's bold wrapper is none", () => {
  expect(
    clean(
      '<b style="font-weight:normal;" id="docs-internal-guid-1"><p dir="ltr">' +
        '<span style="font-weight:400">plain </span><span style="font-weight:700">bold </span>' +
        '<span style="font-style:italic;text-decoration:underline">both</span></p></b>',
    ),
  ).toBe("<p>plain <strong>bold </strong><em><u>both</u></em></p>");
});

test("tables with data stay, and those for layout become text", () => {
  const data = "<table><tbody><tr><th>A</th><td>1</td></tr></tbody></table>";
  expect(clean(`<table width=9 style="x"><thead></thead><tr><th>A</th><td>1</td></tr></table>`)).toBe(
    data,
  );
  expect(clean(`<table><tr><td>${data}</td></tr></table>`)).toBe(`<div>${data}</div>`);
  expect(clean('<table role="presentation"><tr><td>a</td><td>b</td></tr></table>')).toBe(
    "<div>a</div><div>b</div>",
  );
});

test("blocks without a counterpart still start a new line", () => {
  expect(clean("<section>a</section><article>b</article>")).toBe("<div>a</div><div>b</div>");
});

test("line breaks in the source are only visible where they are in the page", () => {
  expect(clean("<p>中文\n换行，\r\n 继续 and\nEnglish</p>")).toBe(
    "<p>中文换行，继续 and\nEnglish</p>",
  );
  expect(clean("<pre>中\n文</pre>")).toBe("<pre>中\n文</pre>");
});

test("only pictures of this message are kept, and emoji become text", () => {
  const picture = `<img src="cid:${ID}" alt="x" width="300">`;
  expect(cleanPastedHtml(picture, (id) => id === ID).html).toBe(picture);
  expect(cleanPastedHtml(picture)).toEqual({ html: "", hasContent: false, droppedPictures: 1 });
  expect(clean('a<img alt="👍🏽" src="https://example.com/e.png">')).toBe("a👍🏽");
});

test("embedded pictures are found and replaced", () => {
  const data = "data:image/png;base64,iVBORw0KGgo=";
  const html = `<p>a<img src="${data}"><img src="${data}"><img src="data:image/gif;base64,xx"></p>`;
  expect(embeddedPictures(html)).toEqual([data, "data:image/gif;base64,xx"]);
  const replaced = replaceEmbedded(html, new Map([[data, ID]]));
  expect(cleanPastedHtml(replaced, () => true)).toEqual({
    html: `<p>a<img src="cid:${ID}"><img src="cid:${ID}"></p>`,
    hasContent: true,
    droppedPictures: 0,
  });
});

test("what the editor copied keeps the description of its edges", () => {
  expect(clean('<meta charset="utf-8"><p data-pm-slice="1 1 []">a</p>')).toBe(
    '<p data-pm-slice="1 1 []">a</p>',
  );
});

test("the styles of the editor are in the style sheet, not injected", () => {
  const styles = readFileSync("src/styles.css", "utf8");
  expect(styles).toContain("white-space: break-spaces");
});

/** What Chromium adds to every block that is copied from Gmail. */
const COPIED =
  "color: rgb(34, 34, 34); font-family: Arial, Helvetica, sans-serif; font-size: small; font-style: normal; " +
  "font-variant-caps: normal; font-weight: 400; letter-spacing: normal; orphans: 2; text-align: start; " +
  "text-indent: 0px; text-transform: none; white-space: normal; background-color: rgb(255, 255, 255); " +
  "text-decoration-style: initial; ";
const USUAL = '<span data-font="Arial" data-kind="sans-serif" data-size="13">';

test("a message from Colimail looks the same when it is copied from Gmail", () => {
  const p = (more: string, text: string) => `<p style="${COPIED}font-size: 14px; margin: 0px;${more}">${text}</p>`;
  const html = clean(
    p("", '<span style="font-family: KaiTi, &quot;Kaiti SC&quot;, serif;"><span style="font-size: 20px;"><span style="color: rgb(197, 34, 31);"><span style="background-color: rgb(255, 242, 168);">红</span></span></span></span>，黑') +
      p(" text-align: center;", "居中") +
      p(" margin: 0px 0px 0px 4em;", "缩进"),
  );
  const usual = USUAL.replace("13", "14");
  expect(html).toBe(
    '<p><span data-font="KaiTi" data-kind="serif" data-size="20" data-ink="red" data-marker="yellow">红</span>' +
      `${usual}，黑</span></p><p data-align="center">${usual}居中</span></p>` +
      `<p data-indent="2">${usual}缩进</span></p>`,
  );
});

test("what was written in Gmail keeps its look", () => {
  const div = (text: string, more = "") => `<div style="${COPIED}${more}">${text}</div>`;
  expect(clean(div('<font face="georgia, serif" size="4" color="#ff0000">Red</font>'))).toBe(
    '<div><span data-font="georgia" data-kind="serif" data-size="18" data-ink="red">Red</span></div>',
  );
  expect(
    clean(div('<b style="color: rgb(0, 0, 255);">blue</b><a href="https://example.com/" style="color: rgb(17, 85, 204);">link</a>')),
  ).toBe(
    `<div><strong>${USUAL.replace(">", ' data-ink="blue">')}blue</span></strong>` +
      `<a href="https://example.com/">${USUAL}link</span></a></div>`,
  );
  expect(clean(div("middle", " text-align: center;"))).toBe(`<p data-align="center">${USUAL}middle</span></p>`);
  // Gmail indents with quotations that have no line.
  const indented = `<blockquote style="${COPIED}margin: 0px 0px 0px 40px; border-width: medium; border-style: none; border-color: currentcolor; padding: 0px;"><div>once</div></blockquote>`;
  expect(clean(indented)).toBe(`<div><p data-indent="1">${USUAL}once</span></p></div>`);
  expect(clean('<blockquote style="margin:0 0 0 .8ex;border-left:1px solid #ccc"><div>quoted</div></blockquote>')).toBe(
    "<blockquote><div>quoted</div></blockquote>",
  );
});

test("the background and the gray of a page are not taken along", () => {
  expect(
    clean('<div style="background-color:#e8f0fe;color:#5f6368"><p>a <mark>b</mark><span style="background-color:#fff">c</span></p></div>'),
  ).toBe(
    '<div><p><span data-ink="gray">a </span><span data-ink="gray" data-marker="yellow">b</span>' +
      '<span data-ink="gray">c</span></p></div>',
  );
  // Black in red is black.
  expect(clean('<p style="color:red"><span style="color:rgb(255,0,0)">a</span><span style="color:#000000">b</span></p>')).toContain(
    "</span>b</p>",
  );
});

test("lists and tables are where they were, without the margins of other programs", () => {
  expect(clean('<ul><li><p style="margin-left:36pt">a</p></li></ul><p style="margin-left:36pt">b</p>')).toBe(
    '<ul><li><p>a</p></li></ul><p data-indent="1">b</p>',
  );
  expect(clean('<table><tr><td align="right">1</td><td>2</td></tr></table>')).toContain(
    '<td><p data-align="right">1</p></td><td>2</td>',
  );
});

test("formats in styles survive the CSP, which empties the styles of parsed documents", () => {
  const parse = DOMParser.prototype.parseFromString;
  const blocked = vi
    .spyOn(DOMParser.prototype, "parseFromString")
    .mockImplementation(function (this: DOMParser, ...args) {
      const page = parse.apply(this, args);
      for (const element of page.querySelectorAll("*")) {
        // As in the application: the attribute is there, but it has no effect.
        Object.defineProperty(element, "style", { value: document.createElement("p").style });
      }
      return page;
    });
  try {
    expect(
      clean(
        '<b style="font-weight:normal"><p><span style="font-weight:400">a</span>' +
          '<span style="font-weight:700">b</span><span style="font-style:italic">c</span></p></b>',
      ),
    ).toBe("<p>a<strong>b</strong><em>c</em></p>");
    expect(clean('<p><span style="text-decoration:underline">u</span></p>')).toBe("<p><u>u</u></p>");
    expect(clean('<p>a<span style="display:none">hidden</span></p>')).toBe("<p>a</p>");
    expect(blocked).toHaveBeenCalled();
  } finally {
    blocked.mockRestore();
  }
});

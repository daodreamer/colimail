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
    "<h1>Title</h1><p><strong>重要</strong>的事情</p>" +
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
        /^(p|div|br|hr|h[123]|ul|ol|li|blockquote|pre|table|tbody|tr|td|th|a|strong|em|u|s|code)$/,
      );
      for (const { name: attribute, value } of element.attributes) {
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

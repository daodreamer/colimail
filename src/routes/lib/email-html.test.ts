import { describe, it, expect } from "vitest";
import {
  EMAIL_FRAME_SANDBOX,
  buildEmailDocument,
  parseEmailFrameMessage,
} from "./email-html";

function build(html: string): Document {
  return new DOMParser().parseFromString(buildEmailDocument(html), "text/html");
}

describe("email iframe sandbox", () => {
  it("never shares the application's origin", () => {
    expect(EMAIL_FRAME_SANDBOX.split(" ")).not.toContain("allow-same-origin");
  });

  it("does not allow popups, forms or top-level navigation", () => {
    expect(EMAIL_FRAME_SANDBOX).toBe("allow-scripts");
  });
});

describe("buildEmailDocument", () => {
  it("keeps the email's content and styles", () => {
    const doc = build(
      `<html><head><style>p { color: red }</style></head>` +
        `<body><p style="margin: 0">Hello <a href="https://example.com/">link</a></p></body></html>`
    );

    expect(doc.querySelector("style")?.textContent).toContain("color: red");
    expect(doc.querySelector("p")?.textContent).toBe("Hello link");
    expect(doc.querySelector("a")?.getAttribute("href")).toBe("https://example.com/");
  });

  it("puts the policy first and only allows its own script", () => {
    const doc = build("<p>Hello</p>");
    const [policy, script] = Array.from(doc.head.children);
    const nonce = script.getAttribute("nonce");

    expect(policy.getAttribute("http-equiv")).toBe("Content-Security-Policy");
    expect(nonce).toMatch(/^[0-9a-f]{32}$/);
    expect(policy.getAttribute("content")).toContain(`script-src 'nonce-${nonce}';`);
    expect(policy.getAttribute("content")).not.toContain("unsafe-inline");
    expect(doc.querySelectorAll("script")).toHaveLength(1);
  });

  it("uses a new nonce for every document", () => {
    const nonce = () => build("<p>Hello</p>").querySelector("script")?.getAttribute("nonce");
    expect(nonce()).not.toBe(nonce());
  });

  it.each([
    ["script in the body", "<p>a</p><script>parent.hacked()</script>"],
    ["script before the head", "<script>parent.hacked()</script><html><head></head></html>"],
    ["script in an SVG", "<svg><script>parent.hacked()</script></svg>"],
    ["nested iframe", `<iframe src="https://evil.example"></iframe>`],
    ["object", `<object data="https://evil.example"></object>`],
    ["embed", `<embed src="https://evil.example">`],
    ["template", `<template shadowrootmode="open"><p>hacked</p></template>`],
    ["refresh", `<meta http-equiv="refresh" content="0;url=https://evil.example">`],
    ["refresh in noscript", `<noscript><meta http-equiv="refresh" content="0"></noscript>`],
  ])("removes: %s", (_name, html) => {
    const doc = build(html);

    expect(doc.documentElement.outerHTML).not.toMatch(/hacked|evil\.example/);
    expect(doc.querySelectorAll("iframe, object, embed, template, noscript")).toHaveLength(0);
    // Only the policy and the script that we add ourselves are left
    expect(doc.querySelectorAll("meta[http-equiv]")).toHaveLength(1);
    expect(doc.querySelectorAll("script")).toHaveLength(1);
  });
});

describe("parseEmailFrameMessage", () => {
  const frame = {} as Window;
  const message = (data: unknown, source: unknown = frame) =>
    parseEmailFrameMessage({ data, source } as MessageEvent, frame);

  it("accepts web links and heights from the email iframe", () => {
    expect(message({ type: "OPEN_LINK", url: "https://example.com/a" })).toEqual({
      type: "open-link",
      url: "https://example.com/a",
    });
    expect(message({ type: "CONTENT_HEIGHT", height: 640 })).toEqual({
      type: "content-height",
      height: 640,
    });
  });

  it("ignores messages from any other window", () => {
    expect(message({ type: "OPEN_LINK", url: "https://example.com" }, {})).toBeNull();
    expect(
      parseEmailFrameMessage(
        { data: { type: "OPEN_LINK", url: "https://example.com" }, source: null },
        null
      )
    ).toBeNull();
  });

  it.each(["javascript:alert(1)", "file:///C:/Windows", "colimail://auth?code=1", "not a url", ""])(
    "refuses to open %s",
    (url) => {
      expect(message({ type: "OPEN_LINK", url })).toBeNull();
    }
  );

  it("refuses to open the application itself", () => {
    expect(message({ type: "OPEN_LINK", url: `${window.location.origin}/#top` })).toBeNull();
  });

  it.each([null, undefined, "text", {}, { type: "CONTENT_HEIGHT", height: "9" }, { type: "CONTENT_HEIGHT", height: NaN }])(
    "ignores malformed message %s",
    (data) => {
      expect(message(data)).toBeNull();
    }
  );
});

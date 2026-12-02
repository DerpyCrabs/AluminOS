import {expect, test} from "bun:test";
import {runInNewContext} from "node:vm";

test("wallpaper survives failures and only the latest request can replace it", async () => {
  let visible: Image;
  class Image extends EventTarget {
    style = {};
    src = "";
    replaceWith(image: Image) { expect(visible).toBe(this); visible = image; }
  }
  const created: Image[] = [];
  const document = Object.assign(new EventTarget(), {
    createElement(tag: string) {
      if (tag !== "img") return {};
      const image = new Image();
      created.push(image);
      return image;
    },
    querySelector: () => ({}),
    head: {append() {}},
    body: {prepend(image: Image) { visible = image; }},
  });
  const requests: {resolve(url: string): void; reject(): void}[] = [];
  const source = await Bun.file(new URL("./desktop-frame.ts", import.meta.url)).text();
  // The panel build supplies ./session. Inject the native request boundary here.
  const script = new Bun.Transpiler({loader:"ts"}).transformSync(
    source.replace('import { sessionRequest } from "./session";', ""));
  runInNewContext(script, {
    document, location: {hash:""}, window: new EventTarget(), URLSearchParams,
    MutationObserver: class { observe() {} }, queueMicrotask() {},
    sessionRequest: () => new Promise<string>((resolve, reject) => requests.push({resolve, reject})),
  });
  const snapshot = (image: string) => document.dispatchEvent(Object.assign(new Event("derp-shell-state"), {
    detail: JSON.stringify({state:{backgrounds:[{output:1, image}]}}),
  }));
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  snapshot("base.png");
  const base = created.at(-1)!;
  base.dispatchEvent(new Event("load"));
  snapshot("/new");
  snapshot("/new");
  expect(requests).toHaveLength(1);
  requests[0].reject();
  await settle();
  expect(visible!).toBe(base);
  snapshot("/new");
  requests[1].resolve("bad");
  await settle();
  created.at(-1)!.dispatchEvent(new Event("error"));
  expect(visible!).toBe(base);
  snapshot("/new");
  snapshot("/other");
  snapshot("/new");
  requests[4].resolve("latest");
  await settle();
  const latest = created.at(-1)!;
  requests[2].resolve("obsolete");
  requests[3].reject();
  await settle();
  snapshot("/new");
  expect(requests).toHaveLength(5);
  expect(created.at(-1)).toBe(latest);
  expect(visible!).toBe(base);
  latest.dispatchEvent(new Event("load"));
  expect(visible!.src).toBe("latest");
  snapshot("superseded.png");
  const superseded = created.at(-1)!;
  snapshot("/new");
  superseded.dispatchEvent(new Event("load"));
  expect(visible!).toBe(latest);
});

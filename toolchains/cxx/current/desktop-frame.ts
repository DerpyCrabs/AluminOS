// Adapt EffectWeb's measured overlay to the native compositor's raster coordinates.
import { sessionRequest } from "./session";

let revision = 0;
let last = "";
let scheduled = false;
const params = new URLSearchParams(location.hash.slice(1));
const group = params.get("page") === "group";
const menu = params.get("menu");

// The native compositor clips measured regions from an output-sized panel view.
if (!menu && !params.has("page")) {
  const style = document.createElement("style");
  style.textContent = ".panel-document > .panel.bottom { margin-top: auto; }";
  style.textContent += "main.desktop.panel-document {position:relative;z-index:1;background:transparent} .desktop-wallpaper {position:absolute;z-index:0;object-fit:cover;pointer-events:none}";
  document.head.append(style);
  type Background = {output:number; image:string; position:string; x:number; y:number; width:number; height:number};
  type Wallpaper = {image: HTMLImageElement; activeWallpaper?: string; pendingWallpaper?: string; generation: number};
  const images = new Map<number, Wallpaper>();
  document.addEventListener("derp-shell-state", event => {
    const backgrounds: Background[] | undefined = JSON.parse((event as CustomEvent<string>).detail).state?.backgrounds;
    if (!backgrounds) return;
    for (const [output, wallpaper] of images) {
      if (!backgrounds.some(head => head.output === output)) {
        wallpaper.generation++;
        wallpaper.image.remove();
        images.delete(output);
      }
    }
    for (const head of backgrounds) {
      let wallpaper = images.get(head.output);
      if (!wallpaper) {
        const image = document.createElement("img");
        image.className = "desktop-wallpaper";
        image.alt = "";
        document.body.prepend(image);
        wallpaper = {image, generation: 0};
        images.set(head.output, wallpaper);
      }
      Object.assign(wallpaper.image.style, {left: head.x + "px", top: head.y + "px", width: head.width + "px",
        height: head.height + "px", objectPosition: ["left", "right"].includes(head.position) ? head.position : "center"});
      if (wallpaper.pendingWallpaper === head.image) continue;
      if (wallpaper.activeWallpaper === head.image && wallpaper.pendingWallpaper === undefined) continue;
      const target = wallpaper;
      const generation = ++target.generation;
      target.pendingWallpaper = undefined;
      if (target.activeWallpaper === head.image) continue;
      target.pendingWallpaper = head.image;
      const current = () => target.generation === generation && target.pendingWallpaper === head.image;
      const failed = () => { if (current()) target.pendingWallpaper = undefined; };
      const load = (url: string) => {
        if (!current()) return;
        const candidate = document.createElement("img");
        candidate.addEventListener("error", failed, {once:true});
        candidate.addEventListener("load", () => {
          if (!current()) return;
          candidate.className = target.image.className;
          candidate.alt = "";
          candidate.style.cssText = target.image.style.cssText;
          target.image.replaceWith(candidate);
          target.image = candidate;
          target.activeWallpaper = head.image;
          target.pendingWallpaper = undefined;
          last = "";
          schedule();
        }, {once:true});
        candidate.src = url;
      };
      if (head.image.includes("/")) {
        void sessionRequest<string>("wallpaper", head.output).then(load).catch(failed);
      } else {
        load("resource://ladybird/desktop/" + encodeURIComponent(head.image));
      }
    }
  });
}

function schedule() {
  if (scheduled || !revision || menu) return;
  scheduled = true;
  requestAnimationFrame(() => {
    scheduled = false;
    // EffectWeb mounts a new strip asynchronously after the native state event.
    // Only measure nodes produced by the paint revision being committed.
    if (group && document.querySelector<HTMLElement>(".group-strip")?.dataset.sceneRevision !== String(revision)) return;
    const elements = group
      ? document.querySelectorAll(".group-strip,.group-strip button,.group-strip .proposal-tab-close")
      : document.querySelectorAll('.panel,.secondary-panel,.popover-shell,.panel button.start,[data-workspace-button],[data-module="sound"],[data-module="system"]');
    const regions = [];
    let tabIndex = 0;
    for (const element of elements) {
      const tabTarget = group && element.matches('.group-strip[data-grouped="true"] [data-tab-id]')
        ? 105 + tabIndex++ : undefined;
      const bounds = element.getBoundingClientRect();
      const workspace = element.getAttribute("data-workspace-button");
      const clip = workspace ? element.parentElement?.getBoundingClientRect() : undefined;
      const x = Math.max(0, Math.floor(bounds.left), Math.ceil(clip?.left ?? 0));
      const y = Math.max(0, Math.floor(bounds.top), Math.ceil(clip?.top ?? 0));
      const width = Math.min(innerWidth, Math.ceil(bounds.right), Math.ceil(clip?.right ?? innerWidth)) - x;
      const height = Math.min(innerHeight, Math.ceil(bounds.bottom), Math.ceil(clip?.bottom ?? innerHeight)) - y;
      if (width <= 0 || height <= 0) continue;
      let target = group
        ? (element.matches(".group-strip,[data-tab-id].selected") ? 100 : 102)
        : (element.matches(".panel button.start") ? 1 : 0);
      if (tabTarget !== undefined) target = tabTarget;
      if (group && element.matches("button.close")) target = 103;
      if (element.getAttribute("data-module") === "sound") target = 2;
      if (element.getAttribute("data-module") === "system") target = 3;
      if (workspace) {
        const match = /^(\d+)\/(\d+)$/.exec(workspace);
        if (!match) continue;
        const output = Number(match[1]), slot = Number(match[2]);
        if (output < 1 || output > 0xffffffff || slot < 1 || slot > 255) continue;
        target = 0x10000 + (output - 1) * 256 + slot;
      }
      regions.push({x, y, width, height, target});
    }
    if (!regions.length) return;
    const frame = {revision, regions};
    const signature = JSON.stringify(frame);
    if (signature === last) return;
    last = signature;
    void sessionRequest("commitFrame", frame).catch(() => {
      if (last !== signature || revision !== frame.revision) return;
      last = "";
      // A newer native configure can arrive before EffectWeb receives its
      // state event. Refresh the snapshot before measuring the next frame.
      void sessionRequest("desktopState", null);
    });
  });
}

document.addEventListener("derp-shell-state", event => {
  const update = JSON.parse((event as CustomEvent<string>).detail).state;
  if (!update?.frameRevision) return;
  revision = update.frameRevision;
  schedule();
});
new MutationObserver(schedule).observe(document.querySelector("main")!, {
  childList: true, subtree: true, attributes: true, characterData: true,
});
window.addEventListener("resize", schedule);

if (menu === "resources") {
  let timer: ReturnType<typeof setTimeout>;
  let active = true;
  async function sample() {
    try {
      const resourceSample = await sessionRequest("resourceSample", null);
      if (active) document.dispatchEvent(new CustomEvent("derp-shell-state", {
        detail: JSON.stringify({state: {resourceSample}}),
      }));
    } finally {
      if (active) timer = setTimeout(() => void sample(), 1000);
    }
  }
  window.addEventListener("pagehide", () => { active = false; clearTimeout(timer); }, {once:true});
  void sample();
}

// LibJS reads the native realtime clock. Align updates to minute boundaries so
// the panel and calendar also follow corrections made to that clock.
if ((!menu && !params.has("page")) || menu === "clock" || menu === "calendar") {
  const format = new Intl.DateTimeFormat("en-GB", {hour:"2-digit", minute:"2-digit"});
  let timer: ReturnType<typeof setTimeout>;
  function tick() {
    const now = Date.now();
    const clockMinute = Math.floor(now / 60000) * 60000;
    document.dispatchEvent(new CustomEvent("derp-shell-state", {
      detail: JSON.stringify({state: {time:format.format(now), clockMinute}}),
    }));
    timer = setTimeout(tick, 60000 - (now - clockMinute));
  }
  // followState is registered during panel module initialization.
  queueMicrotask(tick);
  window.addEventListener("pagehide", () => clearTimeout(timer), {once:true});
}

// The native binding may be installed before EffectWeb subscribes. Ask for the
// current snapshot once every new panel, header and popup has mounted.
queueMicrotask(() => { void sessionRequest("desktopState", null); });

if (params.get("page") === "audio-osd") {
  let lastReading = "";
  let timer: ReturnType<typeof setTimeout>;
  const main = document.querySelector("main")!;
  const painted = new MutationObserver(() => {
    if (!main.querySelector("meter")) return;
    painted.disconnect();
    void sessionRequest("action", {fitMenu:params.get("viewId")});
  });
  painted.observe(main, {childList:true, subtree:true});
  document.addEventListener("derp-shell-state", event => {
    const reading = JSON.parse((event as CustomEvent<string>).detail).state?.audioOsd;
    if (!reading) return;
    const value = JSON.stringify(reading);
    if (value === lastReading) return;
    lastReading = value;
    clearTimeout(timer);
    timer = setTimeout(() => void sessionRequest("action", {menu:"close"}), 1500);
  });
  window.addEventListener("pagehide", () => { painted.disconnect(); clearTimeout(timer); }, {once:true});
}

if (params.get("page") === "blackout") {
  queueMicrotask(() => {
    if (document.querySelector("button.blackout")) void sessionRequest("action", {fitMenu:params.get("viewId")});
  });
}

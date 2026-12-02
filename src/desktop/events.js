document.addEventListener("error", event => {
    if (event.target.matches?.(".cover img, .cover > video")) event.target.hidden = true;
}, true);

const previewSelector = ".video-stage > video";
for (const name of ["waiting", "seeking", "seeked", "playing", "pause", "ended", "error"]) {
    document.addEventListener(name, ({target}) => {
        if (!target.matches?.(previewSelector)) return;
        const stage = target.parentElement;
        const pending = name === "waiting" || name === "seeking";
        stage.querySelector(".video-buffering").hidden = !pending || target.paused || Boolean(target.error);
        if (name === "error") stage.querySelector(".video-error").hidden = false;
    }, true);
}

document.addEventListener("click", event => {
    const retry = event.target.closest("[data-retry-video]");
    if (!retry) return;
    const stage = retry.closest(".video-stage");
    const video = stage.querySelector("video");
    stage.querySelector(".video-error").hidden = true;
    video.load();
    video.focus();
    video.play().catch(() => {
        if (video.isConnected && video.error) stage.querySelector(".video-error").hidden = false;
    });
});

document.addEventListener("playing", event => {
    if (event.target.matches?.(".cover > video")) event.target.dataset.ready = "true";
}, true);

const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
const motionSelector = "video[data-motion-src]";
const visibleMotion = new Set();
const stripSelector = ".card-strip > .one-row";

function updateStrip(row) {
    if (!row?.isConnected) return;
    row.parentElement.querySelector(".strip-back").hidden = row.scrollLeft <= 1;
    row.parentElement.querySelector(".strip-forward").hidden =
        row.scrollLeft + row.clientWidth >= row.scrollWidth - 1;
}

const stripResize = new ResizeObserver(entries => {
    for (const {target} of entries) updateStrip(target);
});

document.addEventListener("scroll", event => {
    if (event.target.matches?.(stripSelector)) updateStrip(event.target);
}, true);

document.addEventListener("click", event => {
    const button = event.target.closest("[data-strip-step]");
    if (!button) return;
    const row = button.parentElement.querySelector(stripSelector);
    const left = Number(button.dataset.stripStep) * Math.max(100, row.clientWidth * 0.84);
    const motion = document.querySelector("#juniper")?.dataset.motion !== "false";
    row.scrollBy({left, behavior: motion && !reducedMotion.matches ? "smooth" : "instant"});
});

function updateMotion(video) {
    if (!reducedMotion.matches && visibleMotion.has(video) && video.isConnected) {
        if (video.getAttribute("src") !== video.dataset.motionSrc) {
            video.hidden = false;
            video.muted = true;
            video.src = video.dataset.motionSrc;
        }
    } else if (video.hasAttribute("src")) {
        video.pause();
        video.removeAttribute("src");
        delete video.dataset.ready;
        video.load();
    }
}

const observeMotion = new IntersectionObserver(entries => {
    for (const entry of entries) {
        if (entry.isIntersecting && entry.target.isConnected) visibleMotion.add(entry.target);
        else visibleMotion.delete(entry.target);
        updateMotion(entry.target);
    }
});

function visitElements(node, selector, visit) {
    if (node.matches?.(selector)) visit(node);
    node.querySelectorAll?.(selector).forEach(visit);
}

new MutationObserver(records => {
    for (const record of records) {
        if (record.type === "attributes") updateMotion(record.target);
        if (record.target.matches?.(stripSelector)) updateStrip(record.target);
        for (const node of record.removedNodes) {
            visitElements(node, stripSelector, row => { if (!row.isConnected) stripResize.unobserve(row); });
            visitElements(node, motionSelector, video => {
                if (video.isConnected) return;
                observeMotion.unobserve(video);
                visibleMotion.delete(video);
                updateMotion(video);
            });
        }
        for (const node of record.addedNodes) {
            visitElements(node, stripSelector, row => stripResize.observe(row));
            visitElements(node, motionSelector, video => observeMotion.observe(video));
        }
    }
}).observe(document.documentElement, {subtree: true, childList: true, attributes: true, attributeFilter: ["data-motion-src"]});

reducedMotion.addEventListener("change", () => visibleMotion.forEach(updateMotion));

document.addEventListener("load", event => {
    const image = event.target;
    const player = image.closest?.(".now-art, .lyrics-stage-cover .cover")?.closest(".app");
    if (image.tagName !== "IMG" || !player) return;
    const canvas = document.createElement("canvas");
    canvas.width = 20;
    canvas.height = 20;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.drawImage(image, 0, 0, 20, 20);
    const data = context.getImageData(0, 0, 20, 20).data;
    let red = 0, green = 0, blue = 0, total = 0;
    for (let i = 0; i < data.length; i += 4) {
        const [r, g, b] = [data[i], data[i+1], data[i+2]];
        if (data[i+3] < 128) continue;
        const weight = 12 + Math.max(r, g, b) - Math.min(r, g, b);
        red += r * weight;
        green += g * weight;
        blue += b * weight;
        total += weight;
    }
    if (total > 0) {
        const color = "rgb(" + [red, green, blue].map(channel => Math.round(channel / total)).join(" ") + ")";
        document.documentElement.style.setProperty("--cover-tone", color);
    }
}, true);

document.addEventListener("pointerdown", event => {
    if (event.button === 3 || event.button === 4) event.preventDefault();
    const clicked = event.target.closest("details.popover");
    document.querySelectorAll("details.popover[open]").forEach(menu => {
        if (menu !== clicked) menu.open = false;
    });
}, true);

document.addEventListener("auxclick", event => {
    if (event.button === 3 || event.button === 4) event.preventDefault();
}, true);

let activeContextMenu = null;

function openMenu(trigger, pointer) {
    const menu = trigger.nextElementSibling;
    if (!menu?.matches(".context-menu")) return;
    if (menu.matches(":popover-open")) {
        menu.hidePopover();
        return;
    }

    menu.querySelectorAll("details[open]").forEach(item => item.open = false);
    menu.showPopover({source: trigger});
    activeContextMenu = menu;
    const anchor = trigger.getBoundingClientRect();
    const {width, height} = menu.getBoundingClientRect();
    const edge = 8;
    const flyout = trigger.parentElement.classList.contains("library-flyout");
    const x = flyout ? anchor.right + edge : (pointer?.clientX ?? anchor.right - width);
    const y = flyout ? anchor.top : (pointer?.clientY ?? anchor.bottom + 5);
    const upper = !pointer && !flyout && y + height > innerHeight - edge
        && anchor.top > height + edge ? anchor.top - height - 5 : y;
    menu.style.left = Math.max(edge, Math.min(x, innerWidth - width - edge)) + "px";
    menu.style.top = Math.max(edge, Math.min(upper, innerHeight - height - edge)) + "px";
    menu.querySelector("button:not(:disabled)")?.focus({preventScroll: true});
}

function contextTrigger(element) {
    return element.closest("[data-context]")?.querySelector("[data-menu-trigger]");
}

document.addEventListener("contextmenu", event => {
    const trigger = contextTrigger(event.target);
    if (!trigger) return;
    event.preventDefault();
    openMenu(trigger, event.detail === 0 && event.clientX === 0 && event.clientY === 0 ? null : event);
}, true);

document.addEventListener("toggle", event => {
    const menu = event.target;
    if (menu.matches?.(".context-menu")) {
        const opened = menu.matches(":popover-open");
        if (opened) activeContextMenu = menu;
        else if (activeContextMenu === menu) activeContextMenu = null;
        menu.previousElementSibling?.setAttribute("aria-expanded", String(opened));
    }
}, true);

document.addEventListener("scroll", event => {
    if (activeContextMenu?.matches(":popover-open") && !activeContextMenu.contains(event.target)) activeContextMenu.hidePopover();
}, true);
window.addEventListener("resize", () => activeContextMenu?.hidePopover());

document.addEventListener("click", event => {
    const trigger = event.target.closest("[data-menu-trigger]");
    if (trigger) {
        openMenu(trigger);
        return;
    }
    const context = event.target.closest(".context-menu");
    if (context && event.target.closest("button")) {
        setTimeout(() => {
            if (!context.matches(":popover-open")) return;
            const trigger = context.previousElementSibling;
            const heldFocus = context.contains(document.activeElement);
            context.hidePopover();
            if (heldFocus && trigger?.isConnected && !document.querySelector('[aria-modal="true"]')) {
                trigger.focus({preventScroll: true});
            }
        }, 0);
    }
    const action = event.target.closest(".popover-body button:not(.icon-button)");
    if (action) setTimeout(() => action.closest("details.popover")?.removeAttribute("open"), 0);
}, true);

document.addEventListener("keydown", event => {
    const context = activeContextMenu?.matches(":popover-open") ? activeContextMenu : null;
    if (context && event.key === "Escape") {
        const trigger = context.previousElementSibling;
        context.hidePopover();
        trigger.focus({preventScroll: true});
        event.preventDefault();
        event.stopPropagation();
        return;
    }
    if (context && context.contains(event.target) && ["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) {
        const items = [...context.querySelectorAll("button:not(:disabled), summary")]
            .filter(item => item.getClientRects().length > 0);
        const index = items.indexOf(event.target);
        const delta = event.key === "ArrowDown" ? 1 : -1;
        const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1
            : (index + delta + items.length) % items.length;
        items[next]?.focus({preventScroll: true});
        event.preventDefault();
        event.stopPropagation();
        return;
    }
    const submenu = context?.contains(event.target) && event.target.closest(".context-submenu");
    if (submenu && (event.key === "ArrowRight" || event.key === "ArrowLeft")) {
        if (event.key === "ArrowRight") {
            submenu.open = true;
            submenu.querySelector("button")?.focus();
        } else {
            submenu.open = false;
            submenu.querySelector("summary")?.focus();
        }
        event.preventDefault();
        event.stopPropagation();
        return;
    }
    if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
        const trigger = contextTrigger(event.target);
        if (trigger) {
            event.preventDefault();
            event.stopPropagation();
            openMenu(trigger);
            return;
        }
    }
    if (event.key === " " && event.target.closest("button, input, select, summary")) {
        event.stopPropagation();
    }
    if (event.key === "Escape") {
        const menu = document.querySelector("details.popover[open]");
        if (menu) {
            menu.open = false;
            menu.querySelector("summary").focus();
            event.preventDefault();
        }
    }
}, true);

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

document.addEventListener("pointerdown", event => {
    if (event.button === 3 || event.button === 4) event.preventDefault();
}, true);

document.addEventListener("auxclick", event => {
    if (event.button === 3 || event.button === 4) event.preventDefault();
}, true);

document.addEventListener("keydown", event => {
    // Space activates the focused control instead of toggling playback.
    if (event.key === " " && event.target.closest("button, input, select, summary")) event.stopPropagation();
}, true);

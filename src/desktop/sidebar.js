const root = document.getElementById("juniper");
const grip = document.getElementById("sidebar-grip");
let drag;
let pendingFrame = 0;

grip.addEventListener("pointerdown", event => {
    if (event.button !== 0 || drag) return;
    document.querySelector(".context-menu:popover-open")?.hidePopover();
    grip.setPointerCapture(event.pointerId);
    drag = {
        id: event.pointerId,
        moved: false,
        width: null,
        collapsed: root.dataset.collapsed,
        originalWidth: root.style.getPropertyValue("--rail-width"),
        start: event.clientX,
        offset: parseFloat(root.style.getPropertyValue("--rail-width")) - event.clientX
    };
    root.dataset.resizing = "true";
});

function resize(x) {
    if (!drag.moved && Math.abs(x - drag.start) < 3) return;
    drag.moved = true;
    const raw = x + drag.offset;
    const collapsed = raw < 152;
    const width = collapsed ? 58 : Math.round(Math.min(340, Math.max(160, raw)));
    if (drag.width === width) return;
    drag.width = width;
    if (root.dataset.collapsed !== String(collapsed)) root.dataset.collapsed = String(collapsed);
    root.style.setProperty("--rail-width", drag.width + "px");
}

grip.addEventListener("pointermove", event => {
    if (drag?.id !== event.pointerId) return;
    drag.latestX = event.clientX;
    if (pendingFrame) return;
    pendingFrame = requestAnimationFrame(() => {
        pendingFrame = 0;
        if (drag) resize(drag.latestX);
    });
});

grip.addEventListener("pointerup", event => {
    if (drag?.id !== event.pointerId) return;
    cancelAnimationFrame(pendingFrame);
    pendingFrame = 0;
    resize(event.clientX);
    if (drag.width !== null) dioxus.send(drag.width);
    drag = null;
    delete root.dataset.resizing;
});

function cancel() {
    const {id, collapsed, originalWidth} = drag;
    cancelAnimationFrame(pendingFrame);
    pendingFrame = 0;
    drag = null;
    root.dataset.collapsed = collapsed;
    root.style.setProperty("--rail-width", originalWidth);
    delete root.dataset.resizing;
    if (grip.hasPointerCapture(id)) grip.releasePointerCapture(id);
}

for (const type of ["pointercancel", "lostpointercapture"]) {
    grip.addEventListener(type, event => {
        if (drag?.id === event.pointerId) cancel();
    });
}

grip.addEventListener("keydown", event => {
    if (!drag || event.key !== "Escape") return;
    cancel();
    event.preventDefault();
    event.stopImmediatePropagation();
});

(() => {
    let activeClock;
    let frame = 0;

    function wordState(word, position) {
        // The three states and gradient sweep follow Spicy Lyrics' LyricsAnimator.
        const {element, start, end} = word;
        const state = position < start ? "waiting" : position >= end ? "sung" : "singing";
        if (element.dataset.word !== state) element.dataset.word = state;
        if (state === "singing") {
            const progress = -20 + 120 * (position - start) / (end - start);
            element.style.setProperty("--word-progress", `${progress.toFixed(1)}%`);
        }
    }

    function timestamp(element) {
        return {element, start: Number(element.dataset.start), end: element.dataset.end === undefined ? Infinity : Number(element.dataset.end)};
    }

    function update(now) {
        frame = 0;
        const clock = activeClock;
        if (!clock?.element.isConnected || !clock.text.isConnected) return;
        const {lines, scroll} = clock;
        const position = clock.position + (clock.running ? Math.max(0, now - clock.anchor) : 0);
        let low = 0, high = lines.length;
        while (low < high) {
            const middle = (low + high) >>> 1;
            if (lines[middle].start <= position) low = middle + 1;
            else high = middle;
        }
        const index = low - 1;
        const singing = index >= 0 && position < lines[index].end ? index : -1;
        if (clock.index !== index || clock.singing !== singing) {
            const previous = clock.singing;
            clock.index = index;
            clock.singing = singing;
            lines.forEach(({element}, i) => {
                const past = i < index || (i === index && singing < 0);
                const near = index < 0 || Math.abs(index - i) <= 1;
                if (element.dataset.past !== String(past)) element.dataset.past = String(past);
                if (element.dataset.near !== String(near)) element.dataset.near = String(near);
                if (i === singing || i === previous || element.classList.contains("active")) {
                    element.classList.toggle("active", i === singing);
                    if (element.matches("button")) element.setAttribute("aria-current", String(i === singing));
                }
            });
            clock.words = singing >= 0 ? Array.from(lines[singing].element.querySelectorAll(".lyric-word"), timestamp) : [];
        }
        for (const word of clock.words) wordState(word, position);
        if (clock.follow && singing >= 0 && clock.centered !== singing && now - clock.manualScroll >= 4500) {
            clock.centered = singing;
            const active = lines[singing].element;
            const shift = active.getBoundingClientRect().top + active.offsetHeight / 2
                - scroll.getBoundingClientRect().top - scroll.clientHeight / 2;
            const smooth = document.getElementById("juniper")?.dataset.motion !== "false" && !reducedMotion.matches;
            scroll.scrollBy({top: shift, behavior: smooth ? "smooth" : "instant"});
        }
        if (clock.running && !document.hidden) frame = requestAnimationFrame(update);
    }

    function sync(changeText) {
        const element = document.querySelector(".lyric-clock");
        const text = element?.nextElementSibling;
        if (!text?.matches(".lyric-text")) { activeClock = undefined; return; }
        const now = performance.now();
        if (activeClock?.element !== element || activeClock.text !== text || changeText) {
            const manualScroll = activeClock?.text === text ? activeClock.manualScroll : -Infinity;
            activeClock = {
                element, text, scroll: element.parentElement,
                lines: Array.from(text.children, timestamp), index: -2, singing: -1, centered: -1,
                words: [], manualScroll,
            };
        }
        activeClock.position = Number(element.dataset.position);
        activeClock.anchor = now;
        activeClock.running = element.dataset.running === "true";
        activeClock.follow = element.dataset.follow === "true";
        if (!frame) frame = requestAnimationFrame(update);
    }

    new MutationObserver(records => {
        let changed = false;
        let syncNeeded = false;
        for (const record of records) {
            if (record.type === "attributes") {
                syncNeeded ||= record.target.matches(".lyric-clock");
            } else {
                const target = record.target;
                changed ||= Boolean(target.closest?.(".lyric-text"));
                syncNeeded ||= Boolean(target.matches?.(".lyric-scroll")) || (activeClock && !activeClock.element.isConnected);
                if (!syncNeeded && !activeClock) {
                    syncNeeded = Array.from(record.addedNodes).some(node => node.matches?.(".lyric-clock") || node.querySelector?.(".lyric-clock"));
                }
            }
        }
        if (syncNeeded || changed) sync(changed);
    }).observe(document.documentElement, {
        subtree: true, childList: true, attributes: true,
        attributeFilter: ["data-position", "data-running", "data-follow"],
    });

    document.addEventListener("wheel", event => {
        if (activeClock?.scroll.contains(event.target)) activeClock.manualScroll = performance.now();
    }, {passive: true});
    document.addEventListener("visibilitychange", () => { if (!document.hidden) sync(false); });
})();

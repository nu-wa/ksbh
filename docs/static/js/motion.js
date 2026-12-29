// Smooth wheel scrolling (Lenis) and parallax in the home page hero.
if (!matchMedia("(prefers-reduced-motion: reduce)").matches) {
    if (typeof Lenis !== "undefined") {
        // Parts that scroll on their own keep the wheel.
        for (const part of document.querySelectorAll(".ksbh-menu, .ksbh-toc, #search")) {
            part.setAttribute("data-lenis-prevent", "");
        }
        const lenis = new Lenis({ lerp: 0.16, anchors: { offset: -96 } });
        const frame = (time) => {
            lenis.raf(time);
            requestAnimationFrame(frame);
        };
        requestAnimationFrame(frame);
    }

    const moving = [...document.querySelectorAll("[data-parallax]")];
    const update = () => {
        for (const part of moving) {
            const shift = scrollY * Number(part.dataset.parallax);
            part.style.transform = `translate3d(0, ${shift}px, 0)`;
            if (part.hasAttribute("data-fade")) {
                part.style.opacity = String(Math.max(0, 1 - scrollY / (innerHeight * 0.55)));
            }
        }
    };

    addEventListener("scroll", update, { passive: true });
    addEventListener("resize", update);
    update();
}

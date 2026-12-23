// Marks the heading being read in the "On this page" list.
const entries = [...document.querySelectorAll(".ksbh-toc a")]
    .map((link) => ({ link, heading: document.getElementById(decodeURIComponent(link.hash.slice(1))) }))
    .filter(({ heading }) => heading);

const mark = () => {
    const atEnd = innerHeight + scrollY >= document.documentElement.scrollHeight - 4;
    const passed = entries.filter(({ heading }) => heading.getBoundingClientRect().top < 160);
    const current = atEnd && scrollY > 0 ? entries.at(-1) : passed.at(-1);
    for (const entry of entries) {
        if (entry === current) entry.link.setAttribute("aria-current", "true");
        else entry.link.removeAttribute("aria-current");
    }
};

if (entries.length) {
    addEventListener("scroll", mark, { passive: true });
    mark();
}

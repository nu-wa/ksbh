// The theme toggle. With no choice stored, the page follows the system.
const root = document.documentElement;
const button = document.getElementById("theme-toggle");
const system = matchMedia("(prefers-color-scheme: light)");
const sun = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>';
const moon = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg>';
const light = () => (root.dataset.theme ? root.dataset.theme === "light" : system.matches);

const show = () => {
    button.innerHTML = light() ? moon : sun;
    button.setAttribute("aria-label", light() ? "Switch to the dark theme" : "Switch to the light theme");
};

button.onclick = () => {
    const next = light() ? "dark" : "light";
    root.dataset.theme = next;
    localStorage.setItem("theme", next);
    show();
    // The home page city is drawn once in the text colour.
    if (document.querySelector("canvas.ksbh-city")) location.reload();
};
show();

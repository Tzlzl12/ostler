const names = {
    "mdbook-theme-default_theme": "跟随系统",
    "mdbook-theme-light": "纸色",
    "mdbook-theme-navy": "暗色",
};

for (const [id, label] of Object.entries(names)) {
    const button = document.getElementById(id);
    if (button) {
        button.textContent = label;
    }
}

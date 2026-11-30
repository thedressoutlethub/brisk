// Loaded last, so every module (icons, app, sidebar) exists before anything starts.
paintStaticIcons();
drawMute();
initSplitters();
invoke("has_tokens").then((ok) => (ok ? start() : showOnboarding(0)));

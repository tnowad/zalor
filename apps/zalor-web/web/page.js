// The page's side of the web build (docs/web.md). A classic script, run before the module that
// starts the app, so that window.zalorBackDepth and window.zalorPage are there when it does.
(() => {
    "use strict";
    const app = () => window.wasmBindings;
    const canvas = document.getElementById("zalor");
    // The largest picture read from a paste, a drop or an opened file (the app's own limit).
    const MAX_PICTURE = 25 * 1024 * 1024;

    // Back: one history entry for each level the app can go back, so the browser's Back pops one
    // level and, with none left, leaves the page.
    {
        // The level of the current entry, and the app's depth.
        let level = history.state?.zalor ?? 0;
        let depth = 0;
        // Set while our own history.go() is on its way.
        let moving = false;
        const sync = () => {
            if (moving) {
                return;
            }
            while (level < depth) {
                history.pushState({ zalor: ++level }, "");
            }
            if (level > depth) {
                moving = true;
                history.go(depth - level);
            }
        };
        // Called by the app at its start and whenever its depth changes. Entries are only added
        // to follow that depth, never to undo a Back, so Back cannot be caught in a loop.
        window.zalorBackDepth = (value) => {
            depth = value;
            sync();
        };
        window.addEventListener("popstate", (event) => {
            const previous = level;
            level = event.state?.zalor ?? 0;
            if (moving) {
                moving = false;
                sync();
                return;
            }
            // Back: pop as many levels. Forward cannot reopen anything, so it does nothing.
            for (let i = level; i < previous; i++) {
                app()?.zalor_back();
            }
        });
    }

    // The visual viewport: the on-screen keyboard.
    {
        const root = document.documentElement.style;
        const viewport = window.visualViewport;
        if (viewport) {
            const fit = () => {
                // Zoomed in (pinch outside the canvas, accessibility settings): leave the page at
                // full size. A canvas that followed the visual viewport would move along with
                // every pan, and its lower part could never be brought into view.
                if (viewport.scale > 1.01) {
                    for (const name of ["--viewport-height", "--viewport-top", "--safe-bottom"]) {
                        root.removeProperty(name);
                    }
                    return;
                }
                const height = viewport.height;
                root.setProperty("--viewport-height", `${height}px`);
                root.setProperty("--viewport-top", `${viewport.offsetTop}px`);
                // The keyboard covers the home indicator, so its inset is not wanted then.
                if (window.innerHeight - height > 100) {
                    root.setProperty("--safe-bottom", "0px");
                } else {
                    root.removeProperty("--safe-bottom");
                }
            };
            viewport.addEventListener("resize", fit);
            viewport.addEventListener("scroll", fit);
            fit();
        }
        // iOS Safari pinch-zooms the page whatever the viewport tag and touch-action say.
        for (const name of ["gesturestart", "gesturechange"]) {
            document.addEventListener(name, (event) => event.preventDefault(), { passive: false });
        }
    }

    // A small message of the page's own, over the app.
    const note = document.getElementById("note");
    const words = {
        en: {
            held: (n) => `Open a chat and tap the message box to add ${n} picture(s).`,
            refused: "A picture could not be taken.",
            others: "The web demo can only take pictures.",
            update: "A new version is ready.",
            reload: "Reload",
            close: "Close",
        },
        vi: {
            held: (n) => `Mở một cuộc trò chuyện và chạm vào ô tin nhắn để thêm ${n} ảnh.`,
            refused: "Không lấy được một ảnh.",
            others: "Bản demo web chỉ nhận ảnh.",
            update: "Đã có phiên bản mới.",
            reload: "Tải lại",
            close: "Đóng",
        },
    };
    let lang = navigator.language?.startsWith("vi") ? "vi" : "en";
    const say = (key, argument, action) => {
        const t = words[lang];
        const text = typeof t[key] === "function" ? t[key](argument) : t[key];
        const span = document.createElement("span");
        span.textContent = text;
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = action ? t.reload : t.close;
        button.addEventListener("click", () => {
            note.hidden = true;
            action?.();
        });
        note.replaceChildren(span, button);
        note.dataset.key = key;
        note.hidden = false;
    };

    // What the app tells the page.
    window.zalorPage = (kind, payload) => {
        if (kind === "tree") {
            const tree = JSON.parse(payload);
            lang = tree.lang;
            document.documentElement.lang = lang;
            window.zalorTree(tree);
        } else if (kind === "badge") {
            const unread = Number(payload);
            document.title = unread > 0 ? `(${unread}) zalor` : "zalor";
            const set = unread > 0 ? navigator.setAppBadge?.(unread) : navigator.clearAppBadge?.();
            // Refused without an installed app or its permission: the title still says it.
            set?.catch(() => {});
        } else if (kind === "pictures") {
            const [held, refused] = payload.split(",");
            if (refused === "true") {
                say("refused");
            } else if (Number(held) > 0) {
                say("held", Number(held));
            } else if (note.dataset.key === "held") {
                note.hidden = true;
            }
        } else if (kind === "signedOut") {
            // Nothing of the account is stored by the page; what shows of it goes.
            note.hidden = true;
        }
    };

    // Pictures pasted, dropped or opened.
    const take = async (files) => {
        let others = false;
        for (const file of files) {
            if (!file.type.startsWith("image/")) {
                others = true;
            } else if (file.size > MAX_PICTURE) {
                say("refused");
            } else {
                app()?.zalor_picture(new Uint8Array(await file.arrayBuffer()));
            }
        }
        if (others) {
            say("others");
        }
    };
    // Capture: eframe stops the events it handles. Text stays eframe's.
    document.addEventListener("paste", (event) => {
        const files = [...(event.clipboardData?.files ?? [])];
        if (files.length) {
            if (!event.clipboardData.getData("text")) {
                event.preventDefault();
            }
            take(files);
        }
    }, true);
    document.addEventListener("dragover", (event) => event.preventDefault());
    document.addEventListener("drop", (event) => {
        event.preventDefault();
        take([...(event.dataTransfer?.files ?? [])]);
    }, true);

    // The system's preferences. The colour scheme is eframe's own.
    const contrast = matchMedia("(prefers-contrast: more)");
    const forced = matchMedia("(forced-colors: active)");
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    const appearance = () =>
        app()?.zalor_appearance(contrast.matches || forced.matches, motion.matches);
    for (const query of [contrast, forced, motion]) {
        query.addEventListener("change", appearance);
    }

    // Text shared to the installed app (manifest share_target), taken out of the address so that
    // a reload does not share it again.
    const shared = () => {
        const query = new URLSearchParams(location.search);
        const parts = ["title", "text", "url"].map((name) => query.get(name)).filter(Boolean);
        if (parts.length) {
            history.replaceState(history.state, "", location.pathname);
            app().zalor_share([...new Set(parts)].join("\n"));
        }
    };

    window.addEventListener("TrunkApplicationStarted", () => {
        app().zalor_language(navigator.language ?? "en");
        appearance();
        shared();
        // Installed app as the opener of picture files (manifest file_handlers).
        window.launchQueue?.setConsumer(async (launch) => {
            take(await Promise.all((launch.files ?? []).map((handle) => handle.getFile())));
        });
        // The colour emoji, after the first picture is up.
        requestAnimationFrame(() => setTimeout(async () => {
            try {
                const response = await fetch("Noto-COLRv1.ttf.br");
                if (response.ok) {
                    app().zalor_emoji(new Uint8Array(await response.arrayBuffer()));
                }
            } catch {
                // Offline without the cached copy: the one-colour emoji stay.
            }
        }));
    });

    // The service worker: offline start, and installing as an app.
    if ("serviceWorker" in navigator) {
        // The first worker of a first visit is not an update.
        let had = navigator.serviceWorker.controller !== null;
        navigator.serviceWorker.addEventListener("controllerchange", () => {
            if (had) {
                say("update", null, () => location.reload());
            }
            had = true;
        });
        window.addEventListener("load", async () => {
            try {
                const registration = await navigator.serviceWorker.register("sw.js", {
                    updateViaCache: "none",
                });
                // A tab left open for days still learns of a new version.
                document.addEventListener("visibilitychange", () => {
                    if (!document.hidden) {
                        registration.update().catch(() => {});
                    }
                });
            } catch (error) {
                // `trunk serve` has no sw.js, and private windows may refuse.
                console.info("no service worker:", error.message);
            }
        });
    }

    canvas.setAttribute("role", "application");
    canvas.setAttribute("aria-label", "zalor");
    canvas.setAttribute("aria-owns", "a11y");
})();

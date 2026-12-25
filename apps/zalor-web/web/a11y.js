// Mirrors egui's accessibility tree (web_a11y.rs) into #a11y, beside the canvas, and sends a
// screen reader's requests back. The mirror never takes the keyboard by itself: Tab and typing
// stay the app's, and only when a screen reader is already in the mirror does focus follow there.
(() => {
    "use strict";
    const host = document.getElementById("a11y");
    const canvas = document.getElementById("zalor");
    // AccessKit role to ARIA role. Roles not listed are plain text or containers.
    const ROLES = {
        Button: "button", CheckBox: "checkbox", Switch: "switch", RadioButton: "radio",
        Link: "link", TextInput: "textbox", MultilineTextInput: "textbox",
        PasswordInput: "textbox", SearchInput: "searchbox", Slider: "slider",
        SpinButton: "spinbutton", ProgressIndicator: "progressbar", Image: "img",
        Heading: "heading", List: "list", ListItem: "listitem", ListBox: "listbox",
        ListBoxOption: "option", Menu: "menu", MenuItem: "menuitem", Dialog: "dialog",
        AlertDialog: "alertdialog", Alert: "alert", Status: "status", Tooltip: "tooltip",
        Group: "group", Tab: "tab", TabList: "tablist", ComboBox: "combobox",
    };
    // Roles whose name is read from their own text.
    const TEXT_NAMED = new Set(["button", "link", "menuitem", "option", "tab", "listitem"]);
    const nodes = new Map();
    let focused = null;
    let moving = false;

    const request = (id, action, value) => window.wasmBindings?.zalor_action(id, action, value);

    const create = (id, role) => {
        const isButton = ROLES[role] === "button";
        const element = document.createElement(isButton ? "button" : "div");
        if (isButton) {
            element.type = "button";
        }
        element.id = `a11y-${id}`;
        element.tabIndex = -1;
        const text = document.createTextNode("");
        element.append(text);
        const entry = { element, text, role, data: null, box: [0, 0] };
        element.addEventListener("click", (event) => {
            event.stopPropagation();
            request(id, "click");
        });
        element.addEventListener("focus", () => {
            if (!moving) {
                request(id, "focus");
            }
        });
        return entry;
    };

    const set = (element, name, value) => {
        if (value === undefined || value === null || value === false) {
            element.removeAttribute(name);
        } else if (element.getAttribute(name) !== String(value)) {
            element.setAttribute(name, String(value));
        }
    };

    const update = (entry, data) => {
        const { element, text, role } = entry;
        const aria = ROLES[role] ?? null;
        set(element, "role", data.modal && !aria ? "dialog" : aria);
        set(element, "aria-modal", data.modal ? "true" : null);
        const name = data.label
            ?? (aria === "textbox" || aria === "searchbox" ? data.placeholder : data.value)
            ?? "";
        const leaf = !data.children;
        const fromText = aria === null || TEXT_NAMED.has(aria) || data.live !== undefined;
        const content = fromText
            ? (leaf ? name : "")
            : (aria === "textbox" || aria === "searchbox" ? data.value ?? "" : "");
        if (text.data !== content) {
            text.data = content;
        }
        const needsLabel = !(fromText && leaf) && (aria !== null || data.modal);
        set(element, "aria-label", needsLabel && name ? name : null);
        set(element, "aria-description", data.description === name ? null : data.description);
        set(element, "aria-placeholder", data.placeholder === name ? null : data.placeholder);
        // A button that is on or off is pressed, not checked.
        set(element, "aria-checked", aria === "button" ? null : data.checked);
        set(element, "aria-pressed", aria === "button" ? data.checked : null);
        set(element, "aria-selected", data.selected);
        set(element, "aria-expanded", data.expanded);
        set(element, "aria-disabled", data.disabled ? "true" : null);
        set(element, "aria-live", data.live);
        set(element, "aria-atomic", data.live ? "true" : null);
        set(element, "aria-valuenow", data.number);
        set(element, "aria-valuemin", data.min);
        set(element, "aria-valuemax", data.max);
    };

    window.zalorTree = (tree) => {
        const byId = new Map(tree.nodes.map((node) => [node.id, node]));
        const seen = new Set();
        const place = (id, parent, index, origin) => {
            const data = byId.get(id);
            if (!data || seen.has(id)) {
                return false;
            }
            seen.add(id);
            let entry = nodes.get(id);
            if (!entry || entry.role !== data.role) {
                entry?.element.remove();
                entry = create(id, data.role);
                nodes.set(id, entry);
            }
            const key = JSON.stringify(data);
            const [x, y, width, height] = data.bounds ?? [origin[0], origin[1], 1, 1];
            if (entry.data !== key) {
                update(entry, data);
                entry.data = key;
            }
            const style = entry.element.style;
            style.left = `${x - origin[0]}px`;
            style.top = `${y - origin[1]}px`;
            style.width = `${Math.max(width, 1)}px`;
            style.height = `${Math.max(height, 1)}px`;
            // Index 0 of an element's nodes is its own text.
            const at = parent === host ? index : index + 1;
            if (parent.childNodes[at] !== entry.element) {
                parent.insertBefore(entry.element, parent.childNodes[at] ?? null);
            }
            let placed = 0;
            for (const child of data.children ?? []) {
                if (place(child, entry.element, placed, [x, y])) {
                    placed++;
                }
            }
            return true;
        };
        if (tree.root) {
            place(tree.root, host, 0, [0, 0]);
        }
        for (const [id, entry] of nodes) {
            if (!seen.has(id)) {
                entry.element.remove();
                nodes.delete(id);
            }
        }
        follow(tree.focus, tree.root);
    };

    const follow = (id, root) => {
        const entry = id !== root ? nodes.get(id) : undefined;
        const active = document.activeElement;
        if (active && active !== canvas && !host.contains(active)) {
            // The hidden field that takes the typing: it is named after the field on screen.
            if (active.tagName === "INPUT" || active.tagName === "TEXTAREA") {
                const data = entry && JSON.parse(entry.data);
                set(active, "aria-label", data?.label ?? data?.placeholder ?? data?.description ?? null);
            }
        }
        if (id === focused) {
            return;
        }
        focused = id;
        if (host.contains(active)) {
            moving = true;
            entry?.element.focus({ preventScroll: true });
            moving = false;
        } else {
            set(canvas, "aria-activedescendant", entry ? entry.element.id : null);
        }
    };

    host.addEventListener("keydown", (event) => {
        // Back to the app, which has its own Tab order and Escape.
        if (event.key === "Tab" || event.key === "Escape") {
            canvas.focus();
        }
    });
})();

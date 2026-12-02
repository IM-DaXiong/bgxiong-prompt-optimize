export type WindowLayerOptions = {
  active: boolean;
  modal: boolean;
  onEscape?: () => void;
  onCommandKey?: (event: KeyboardEvent) => void;
};

export type WindowLayerEntry = {
  node: HTMLDivElement;
  owner: { current: WindowLayerEntry | null } | null;
  options: WindowLayerOptions;
  returnFocus: HTMLElement | null;
  order: number;
};

const stacks = new WeakMap<Document, WindowLayerStack>();
const INITIAL_FOCUS = '[data-window-layer-initial-focus]:not([disabled])';
const FOCUSABLE = 'button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex], [contenteditable="true"]';

function focusable(root: HTMLElement) {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (element) => element.tabIndex >= 0 && !element.closest('[inert], [hidden], [aria-hidden="true"]') &&
      element.getClientRects().length > 0,
  );
}

export class WindowLayerStack {
  readonly host: HTMLDivElement;
  private entries: WindowLayerEntry[] = [];
  private leases = 0;
  private sequence = 0;
  private focusing = false;

  private readonly document: Document;

  constructor(document: Document) {
    this.document = document;
    this.host = document.createElement("div");
    this.host.dataset.windowLayerHost = "";
  }

  retain() {
    if (++this.leases !== 1) return;
    if (!this.host.isConnected) this.document.body.append(this.host);
    this.document.addEventListener("pointerdown", this.onPointerDown, true);
    this.document.addEventListener("focusin", this.onFocusIn);
    this.document.defaultView?.addEventListener("keydown", this.onKeyDown);
  }

  release() {
    if (--this.leases !== 0) return;
    this.document.removeEventListener("pointerdown", this.onPointerDown, true);
    this.document.removeEventListener("focusin", this.onFocusIn);
    this.document.defaultView?.removeEventListener("keydown", this.onKeyDown);
    // StrictMode replays layout effects. Keep the host stable throughout the commit.
    queueMicrotask(() => {
      if (!this.leases) this.host.remove();
    });
  }

  reserveOpen() {
    return ++this.sequence;
  }

  register(entry: WindowLayerEntry, order?: number) {
    entry.returnFocus = this.activeElement();
    entry.order = order ?? this.reserveOpen();
    this.entries.push(entry);
    this.sort();
    this.refresh();
    this.focusOnOpen(entry);
  }

  update(entry: WindowLayerEntry, options: WindowLayerOptions, order?: number) {
    const previous = entry.options;
    entry.options = options;
    if (previous.active === options.active && previous.modal === options.modal) return;
    if (!previous.active && options.active) {
      entry.returnFocus = this.activeElement();
      entry.order = order ?? this.reserveOpen();
      this.sort();
    }
    const hadFocus = entry.node.contains(this.activeElement());
    this.refresh();
    if (hadFocus && previous.active && !options.active) this.restoreFocus(entry);
    if (!previous.active && options.active) this.focusOnOpen(entry);
    else this.ensureModalFocus();
  }

  unregister(entry: WindowLayerEntry) {
    const index = this.entries.indexOf(entry);
    if (index < 0) return;
    const hadFocus = entry.node.contains(this.activeElement());
    this.entries.splice(index, 1);
    this.refresh();
    if (hadFocus) this.restoreFocus(entry);
    this.ensureModalFocus();
  }

  activate(entry: WindowLayerEntry, order?: number) {
    if (!this.isVisible(entry) || entry.node.inert) return;
    if (order === undefined && this.top() === entry) return;
    if (order !== undefined && order <= entry.order) return;
    entry.order = order ?? this.reserveOpen();
    this.sort();
    this.refresh();
  }

  private sort() {
    const ranks = new Map(this.entries.map((entry) => {
      let order = entry.order;
      let depth = 0;
      for (let owner = entry.owner?.current; owner; owner = owner.owner?.current) {
        order = Math.max(order, owner.order);
        depth += 1;
      }
      return [entry, { order, depth }] as const;
    }));
    this.entries.sort((a, b) => {
      const left = ranks.get(a)!;
      const right = ranks.get(b)!;
      return left.order - right.order || left.depth - right.depth || a.order - b.order;
    });
  }

  private activeElement() {
    return this.document.activeElement as HTMLElement | null;
  }

  private isVisible(entry: WindowLayerEntry): boolean {
    if (!entry.options.active) return false;
    if (!entry.owner) return true;
    const owner = entry.owner.current;
    return Boolean(owner && this.entries.includes(owner) && this.isVisible(owner));
  }

  hasOpenLayer() {
    return this.top() !== undefined;
  }

  private top() {
    return this.entries.findLast((entry) => this.isVisible(entry));
  }

  private blocker() {
    return this.entries.findLast((entry) => entry.options.modal && this.isVisible(entry));
  }

  private refresh() {
    const blocker = this.blocker();
    const blockerIndex = blocker ? this.entries.indexOf(blocker) : -1;
    for (const [index, entry] of this.entries.entries()) {
      entry.node.style.zIndex = String(index + 1);
      entry.node.inert = !this.isVisible(entry) || index < blockerIndex;
      // A child portal must not outlive its owner's visible session.
      entry.node.hidden = Boolean(entry.owner && (!entry.owner.current || !this.isVisible(entry.owner.current)));
    }
  }

  private restoreFocus(entry: WindowLayerEntry) {
    const previous = entry.returnFocus;
    if (!previous?.isConnected || previous.closest("[inert]")) return;
    previous.focus({ preventScroll: true });
  }

  private allowedFocus() {
    const blocker = this.blocker();
    if (!blocker) return null;
    return this.entries.slice(this.entries.indexOf(blocker)).filter((entry) => this.isVisible(entry));
  }

  private focusOnOpen(entry: WindowLayerEntry) {
    if (this.top() === entry) entry.node.querySelector<HTMLElement>(INITIAL_FOCUS)?.focus({ preventScroll: true });
    this.ensureModalFocus();
  }

  private ensureModalFocus() {
    const allowed = this.allowedFocus();
    const active = this.activeElement();
    if (!allowed || this.focusing || allowed.some(({ node }) => node.contains(active))) return;
    const top = allowed.at(-1)?.node;
    if (!top) return;
    this.focusing = true;
    try {
      (top.querySelector<HTMLElement>(INITIAL_FOCUS) ?? top.querySelector<HTMLElement>("[autofocus]") ?? focusable(top)[0] ?? top).focus({ preventScroll: true });
    } finally {
      this.focusing = false;
    }
  }

  private onFocusIn = () => this.ensureModalFocus();

  private onPointerDown = (event: PointerEvent) => {
    if (event.button !== 0 || event.defaultPrevented) return;
    const path = event.composedPath();
    if ((path[0] as Element | undefined)?.hasAttribute?.("data-app-modal-overlay")) return;
    const node = path.find((target) => (target as HTMLElement).dataset?.windowLayer !== undefined);
    const entry = this.entries.find((candidate) => candidate.node === node);
    if (entry) this.activate(entry);
  };

  private onKeyDown = (event: KeyboardEvent) => {
    if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
    const top = this.top();
    if (!top) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!event.repeat) top.options.onEscape?.();
      return;
    }
    if (event.key === "Tab") {
      const allowed = this.allowedFocus();
      if (!allowed) return;
      const targets = allowed.flatMap(({ node }) => focusable(node));
      const current = targets.indexOf(this.activeElement()!);
      const index = event.shiftKey
        ? (current <= 0 ? targets.length - 1 : current - 1)
        : (current + 1) % targets.length;
      event.preventDefault();
      (targets[index] ?? top.node).focus();
      return;
    }
    if (top.node.contains(this.activeElement())) top.options.onCommandKey?.(event);
  };
}

export function getWindowLayerStack(document: Document) {
  let stack = stacks.get(document);
  if (!stack) {
    stack = new WindowLayerStack(document);
    stacks.set(document, stack);
  }
  return stack;
}

export function reserveWindowLayerOpen(ownerDocument = typeof document === "undefined" ? undefined : document) {
  return ownerDocument ? getWindowLayerStack(ownerDocument).reserveOpen() : undefined;
}

export function windowLayerOwnsEscape(document: Document) {
  return stacks.get(document)?.hasOpenLayer() === true;
}

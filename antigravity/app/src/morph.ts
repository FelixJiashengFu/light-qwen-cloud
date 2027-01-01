// Updates the page in place instead of replacing it. Replacing would reset
// scroll positions, close opened sections, drop text selections and lose
// clicks that fall on a redraw, several times a second while a reply streams.

function keyOf(node: Node): string {
  if (!(node instanceof Element)) return '';
  return node.getAttribute('data-key') || node.id || node.getAttribute('data-input') || '';
}

function sameNode(a: Node, b: Node): boolean {
  if (a.nodeType !== b.nodeType || a.nodeName !== b.nodeName || keyOf(a) !== keyOf(b)) return false;
  if (!(a instanceof Element) || !(b instanceof Element)) return true;
  // A button that gets another purpose becomes another button, so a click that
  // began before the update cannot trigger the new one.
  return a.classList[0] === b.classList[0] && a.getAttribute('data-act') === b.getAttribute('data-act');
}

/** Attributes that belong to the user: opened sections and resized text boxes. */
function keepAttribute(el: Element, name: string): boolean {
  return (name === 'open' && el.nodeName === 'DETAILS') || (name === 'style' && el.nodeName === 'TEXTAREA');
}

function update(from: Node, to: Node) {
  if (!(from instanceof Element) || !(to instanceof Element)) {
    if (from.nodeValue !== to.nodeValue) from.nodeValue = to.nodeValue;
    return;
  }
  // Messages hold no form fields, so an equal one needs no closer look.
  if (from.hasAttribute('data-static') && from.isEqualNode(to)) return;
  for (const { name, value } of Array.from(to.attributes)) {
    if (from.getAttribute(name) !== value) from.setAttribute(name, value);
  }
  for (const { name } of Array.from(from.attributes)) {
    if (!to.hasAttribute(name) && !keepAttribute(from, name)) from.removeAttribute(name);
  }
  // The value below is enough for a text box. New text inside its tags makes the
  // browser fill the box again, which moves the cursor to the end.
  if (!(from instanceof HTMLTextAreaElement)) morphChildren(from, to);
  if (from instanceof HTMLInputElement && to instanceof HTMLInputElement) {
    if (from.checked !== to.checked) from.checked = to.checked;
    if (from.value !== to.value) from.value = to.value;
  } else if (
    (from instanceof HTMLTextAreaElement && to instanceof HTMLTextAreaElement) ||
    (from instanceof HTMLSelectElement && to instanceof HTMLSelectElement)
  ) {
    if (from.value !== to.value) from.value = to.value;
  }
}

/** Make the children of `from` look like those of `to`, keeping nodes that match. */
export function morphChildren(from: Element, to: Element | DocumentFragment) {
  const next = Array.from(to.childNodes);
  const wanted = new Set(next.map(keyOf).filter(Boolean));
  const keyed = new Map<string, ChildNode>();
  for (const node of Array.from(from.childNodes)) {
    const key = keyOf(node);
    if (key && !keyed.has(key)) keyed.set(key, node);
  }
  let current = from.firstChild;
  const drop = () => {
    const gone = current;
    current = gone?.nextSibling ?? null;
    gone?.remove();
  };
  for (const node of next) {
    // Remove what has no place any more rather than moving the nodes behind
    // it: a moved node loses its scroll position and focus.
    while (current && !sameNode(current, node) && !wanted.has(keyOf(current))) drop();
    if (current && sameNode(current, node)) {
      const kept: ChildNode = current;
      current = kept.nextSibling;
      update(kept, node);
      continue;
    }
    const moved = keyed.get(keyOf(node));
    if (moved && moved.parentNode === from && sameNode(moved, node)) {
      from.insertBefore(moved, current);
      update(moved, node);
    } else {
      from.insertBefore(node, current);
    }
  }
  while (current) drop();
}

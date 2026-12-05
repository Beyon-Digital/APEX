import { useRef, useState } from 'react';
import type React from 'react';

const PAGE = 10;

/**
 * A keyboard path through a long list: one item is in the tab order, the arrow, Home, End and Page
 * keys move it, Enter does the item's main action and Tab reaches the item's own controls. The same
 * rules as `DataGrid`, for entries that are not rows of figures.
 */
export function useRovingList(keys: string[]) {
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const found = activeKey === null ? -1 : keys.indexOf(activeKey);
  // When the active item goes (filtered out, past the newest read), the one in its place is next.
  const lastIndex = useRef(0);
  const activeIndex = found >= 0 ? found : Math.min(lastIndex.current, Math.max(keys.length - 1, 0));
  if (found >= 0) lastIndex.current = found;
  const elements = useRef(new Map<string, HTMLElement>());

  const move = (index: number) => {
    const key = keys[Math.min(Math.max(index, 0), keys.length - 1)];
    if (key === undefined) return;
    setActiveKey(key);
    elements.current.get(key)?.focus();
  };

  return {
    isActive: (key: string) => keys[activeIndex] === key,
    itemProps: (key: string, onActivate?: () => void) => ({
      ref: (element: HTMLElement | null) => {
        if (element) elements.current.set(key, element);
        else elements.current.delete(key);
      },
      tabIndex: keys[activeIndex] === key ? 0 : -1,
      onFocus: () => setActiveKey(key),
      onKeyDown: (event: React.KeyboardEvent) => {
        if (event.target !== event.currentTarget || event.altKey || event.ctrlKey || event.metaKey) return;
        const index = keys.indexOf(key);
        const to: Record<string, number> = { ArrowDown: index + 1, ArrowUp: index - 1, PageDown: index + PAGE, PageUp: index - PAGE, Home: 0, End: keys.length - 1 };
        if (event.key in to) {
          event.preventDefault();
          move(to[event.key]);
        } else if (event.key === 'Enter' && onActivate) {
          event.preventDefault();
          onActivate();
        }
      },
    }),
  };
}

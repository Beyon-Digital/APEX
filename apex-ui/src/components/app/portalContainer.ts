import { createContext } from 'react';

/** Where floating lists go when they are inside a modal; `null` means the document body. */
export const PortalContainer = createContext<HTMLElement | null>(null);

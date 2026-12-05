import { createContext, useContext } from 'react';

/** Whether controls inside a grid cell are in the tab order: only those of the active row are. */
export const RowTabIndex = createContext(0);
export const useRowTabIndex = () => useContext(RowTabIndex);

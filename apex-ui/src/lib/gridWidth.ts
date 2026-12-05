/** One tabular character at the grid's 12px, and the cell's padding either side. */
const CHARACTER_PX = 7.5;
const PADDING_PX = 16;

/** A column wide enough that none of its numbers is ever cut short. */
export const fitWidth = (texts: string[], least: number) => Math.ceil(texts.reduce((wide, text) => Math.max(wide, text.length * CHARACTER_PX + PADDING_PX), least));

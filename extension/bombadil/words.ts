/**
 * The words the run types, and what is known about each. Judging only these
 * is what lets a random run say which words must be marked without a second
 * spell checker: a word broken by a stray key is left unjudged.
 */
export const TYPOS = ['recieve', 'teh', 'wrold', 'seperate', 'definately'] as const;
export const KNOWN = ['the', 'cat', 'dog', 'sat', 'ran', 'mat', 'tree', 'past', 'can', 'on'] as const;

/** Which trigger the window under test uses, left on the page by the runner. */
export type Trigger = 'onChange' | 'onSave';

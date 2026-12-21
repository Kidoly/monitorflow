import type { Catalog, Translation } from "../catalog";

/** Tags on servers (ADR-0240): their names and colours, and Settings › Tags. */
export const en = {
  "color.gray": "Gray",
  "color.blue": "Blue",
  "color.teal": "Teal",
  "color.green": "Green",
  "color.yellow": "Yellow",
  "color.orange": "Orange",
  "color.red": "Red",
  "color.purple": "Purple",
} as const satisfies Catalog;

export const fr: Translation<typeof en> = {
  "color.gray": "Gris",
  "color.blue": "Bleu",
  "color.teal": "Turquoise",
  "color.green": "Vert",
  "color.yellow": "Jaune",
  "color.orange": "Orange",
  "color.red": "Rouge",
  "color.purple": "Violet",
};

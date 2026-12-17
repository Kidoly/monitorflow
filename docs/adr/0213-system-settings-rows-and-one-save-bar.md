# ADR-0213: System settings pages: setting rows, one save bar, forms in place

Date: 2026-12-17
Status: accepted; amends the web part of ADR-0133

## Context

The System pages of Settings (General, Server update, Backups, License, plus AI and Plugins) grew one form per section, each with its own Save button, its fields in a grid with the label above. General had four Save buttons for four sections; a change in two of them took two saves, and nothing said which section still held an unsaved change. Installing a license key and approving a plugin publisher were forms always open at the bottom of their page.

The December 2026 redesign mockup draws these pages as one 760 px column of cards. A setting is a row: its name and a grey sentence at the left, its control at the right (a field with its unit inside, "12 hours", a select or a switch). General ends with one bar, held at the bottom of the window, that counts the unsaved changes and offers Cancel and Save. Installing a key and approving a publisher are form pages of their own, behind a button of the page.

## Decision

**Rows.** Each setting of these pages is a row of a card: words at the left, control at the right, on its own line under the words on a phone. A value fixed by the server's configuration shows in place of the control, the note saying where it is set.

**One save bar on General.** Every section of General keeps its draft; the bar appears once one differs from what the server holds, with the number of changes, Cancel (back to the server's values) and Save. Save sends each changed section in the order of the page: the server address, then the sign-in and package settings in one request, then retention, then remote access. Each request is the one the section sent before: the API does not change. A section that fails keeps its draft and its error in the bar; those saved before it stay saved. When the new retention is shorter, Save asks first, as the retention section did, since it deletes data.

**Forms in place.** "Install a key" on License and "Approve a publisher" on Plugins open the form page in place of the page, with a way back. The address does not change: these forms keep no state worth a link, and a static export (ADR-0014) adds a page per address.

## Consequences

- A new setting of General reports its draft to the bar; a section with its own Save button would bring back the problem this decision solves.
- A save across sections is not atomic: a failure in one leaves the others saved, and the bar says which one failed.
- The back button of the browser leaves a form in place for the previous page, not the page behind the form.

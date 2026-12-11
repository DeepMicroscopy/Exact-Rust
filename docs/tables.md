# Tables

An image set can have **tables**: spreadsheets for data that belongs to the images (scores, clinical values, sample lists). Open them with
**Tables** on the image set page. Everyone who may see the image set can read its tables; changing them needs the right to annotate in the set.

- **Editing**: click a cell and type, double-click or Enter to edit, Tab and Enter move on, Escape drops what you typed. Select a block
  with the mouse or Shift+arrows; Ctrl+C, X and V copy, cut and paste (also with Excel or Sheets). Right-click for rows and columns
  (insert, delete, hide). Double-click a header to rename the column, drag its right edge to change the width. Filters sit under the headers.
- **Versions**: *Save* makes a new version (with an optional comment). *History* shows every version; click one to look at it, *Restore
  this version* brings it back into the editor to be saved as the newest one. Only the newest version is stored in full, older ones as small
  patches.
- **Import / export**: *Import CSV* takes a file with a comma, semicolon, tab or pipe as delimiter (with or without a header row) and makes
  it a new version. *CSV* and *XLSX* export the saved version; the XLSX has the header coloured, your column widths, and links for references.
- **References**: right-click a cell, *Insert a reference to an image set or image*. The cell then shows the name and links to it. (They are
  stored as `/images/imageset/<id>/` and `/annotations/<id>/`, as in the old EXACT.)
- **Display** (your own, other users do not see it): hide columns and rows, widths.

Tables of the old EXACT are the same database tables (`tables_tabledataset`, `tables_tableversion`, `tables_tableviewsettings`): existing
tables with their history appear here unchanged. API: header of `crates/exact-api/src/v2/tables.rs`.

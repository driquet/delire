# Status is per member, not per item

On a shared list each member has their own status, deadline, favourite and note for every item, so a list everyone must read works (a team reading list) and one person's reading never clears another's queue. Item content and importance stay shared. Status rows are created lazily on a member's first action and `expired` is derived from the deadline, so a list with many members costs nothing until people act.

The status itself is two values, `unread` and `archived`, with a reason for archived items (`read`, `not_interesting`, `expired`). An earlier model had five statuses (unread, opened, read, dismissed, expired) and an opening rule that pushed the deadline; it was more than people wanted to think about, and the reason keeps the distinctions a curator needs.

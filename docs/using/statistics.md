# Statistics

What came in, and what became of it. délire only tells you: it never changes a list by itself.

## My statistics

**My statistics**, at the bottom of the sidebar, is only about you. It covers the last month, quarter or year up to today, or the days you choose, in your time zone. It gives, over all your lists and then for each:

- **Came in**: the items added, and how long they take together
- **Read**: those you marked Done, and how long they take
- **Not for me**, **Expired** and **Favourites**

Under each list, the first bar is what came in, the second what left your queue: read, not for me and expired. When the first is longer, your queue grows. What you read may have come in before the period.

**At least 3 times as many came in as I read** shows on such a list, from 10 items in.

How each item counts:

- By where it stands now. One you read and then put back in your queue is not read.
- On the day it was added, the day you archived it, or the day it expired for you, [breaks](items.md#taking-a-break) and snoozes included.
- When you join a list, what is still unread counts as in that day. What had already expired does not count.
- A favourite counts if its item is counted in the period: délire does not know when you starred it.
- A [link in several lists](items.md#a-link-in-several-lists) counts in each of them, but once in **All lists**, where it has expired only once it has in every list.

Items without a length are left out of the hours, and the page says how many. Give them one in **Edit**.

## A list's statistics

On a list's page, **General** says what became of its items in the last month, by importance, for all its members together. Every member sees it.

Each item counts once: as read if anyone read it, else as not for me if anyone said so, else as expired once it has left everyone's queue. Favourites are counted apart, among these items and those added in the month.

For any other period, use [the API](../integrations/api.md#statistics-of-a-list).

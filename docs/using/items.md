# Items and expiry

## Importance and expiry

Whoever adds an item gives it an importance, which sets how high it ranks and how long it stays unread before it expires:

| Importance | For | Expires after |
|---|---|---|
| Must | What you would regret missing | never |
| High | Clearly relevant | 30 days |
| Normal | Probably interesting | 14 days |
| Low | Nice to have | 5 days |

These durations are the defaults. Administrators change them for the instance, and owners for a list. A change applies to items added afterwards.

An expired item leaves your queue for your archive. Nothing is deleted on its own.

## Your queue

**Unread** shows your items from every list, or from the one you pick. The order combines importance with the time left, so an item sinks as it gets closer to expiring. You can also sort by importance or by date added.

From a card:

- **Done** archives the item. **Undo** shows for a few seconds and puts it back as it was.
- **★** makes it a favourite: worth keeping, more than merely read. It can be archived and still be a favourite.
- **Snooze**, in an item's last 3 days, gives it more time. On the item's page you can snooze it earlier, once that adds at least an hour. From the third time, the item says how many times you snoozed it; only you see that.

### Pick for me

The dice, next to the search box, picks what to read:

- **Surprise me** opens a random unread item.
- **I have** 5, 10, 20 or 40 minutes keeps what you can read in that time.

### One at a time

The button with a stack of cards, next to the search box, shows your queue one item at a time. It follows the list, search and sort you are on, and leaves out what is already archived.

- **Done**, **Not for me** and **Snooze** answer the item and bring the next one.
- **Skip** leaves the item as it is and brings the next one. What you skip or snooze does not come again until you start over.
- **Undo** takes back Done or Not for me and shows that item again. After Skip or Snooze, **Go back** shows the item again, but a snooze stays. You can go back this way to the first item, then on again with **Skip**; items you answered are passed over, except the last one, which **Undo** brings back.
- **Open** leads to the original page, in a new tab, and a click on the title to the item's page.
- **My note**, under the item, saves as you type.

After "I have 20 minutes", it goes through the items picked at the start, without adding others as you answer.

### A link in several lists

When several of your lists have the same link, it shows once, with the names of the lists. What you do with it counts in all of them: **Done**, **Not for me**, **Snooze**, **Undo**, **Unarchive** and **★**, even from the page of one list, where the item says "also in" and the others' names. So the members of each list see that you read it.

- What you had already archived in one list stays as it was, and **Undo** only brings back what you just archived.
- It expires when it has expired in every list. If it is a Must in one of them, it stays.
- Your note stays on one item. At the end of the item, **also in** leads to the others.
- If someone adds the link to another of your lists later, it is back in your queue.

The number next to each list in the sidebar counts that list alone, so they can add up to more than Unread.

### Last call

Above your queue, délire says how many items expire in the next 3 days: "4 expire soon". Click it to see them, soonest first, and decide:

- **Snooze** gives an item more time. It is not there when a snooze would add less than an hour.
- **Not for me** archives it. **Undo** shows for a few seconds.
- **Snooze all** and **Archive all**, at the bottom, do it for every item on the page. Snooze all is there when at least one item can be snoozed, and Archive all asks first.

For a longer view, search `expires:<7d`.

To mark an item as read, open it and use **Done**.

### Taking a break

Before a holiday, go to Settings, Preferences, and under **Reading break** give the day you are back. Until that day starts, in your time zone:

- Your items wait instead of expiring. Every one gets as much more time as the break lasts.
- What is added meanwhile, by others or by a feed, waits too: its time starts when you are back.
- Your queue keeps its order, and says until when the break is on.

What had already expired stays in your archive. The break ends on its own. You can also change the day, or **End the break** early: your items then get only the time it really lasted. A break lasts up to a year.

If you change your time zone, you are still back on the same day.

One exception: when an editor lowers an item's importance, its new, shorter time counts from the day it was added. If that was over before your break, the item expires, even while you are away.

Only your own queue waits. Other members see your items as unread, and are not told that you are away.

### I have 20 minutes

Once you pick a time, délire goes down your queue and takes what fits, skipping what is too long for the time left. It picks from the list and search you are on; **No limit**, above the items, goes back to all of it. Items without a length are left out, and the page says how many: give them one in **Edit**.

Marking an item Done leaves the others in place. Loading the page again picks anew, for the whole time, from what is left.

For any other time, type it in the search box: `is:unread fits:15`.

## An item's page

![An item's page, with its reason, summary, and a box for a note](../images/item.png)

Click a title to see the whole item. **Open** leads to the original page. Below are:

- **My note**, saved as you type. It is for you and for whoever curates the list; every member can read it.
- **Not for me**, which archives the item as not interesting, and **Done**.
- What other members did with it.
- For editors: **Move**, **Refresh**, **Edit** and **Delete**.

**Refresh** reads the web page again to fill in what is missing, for instance when it could not be read at first. It overwrites nothing, but an item without a length, of type Other or Feed entry, becomes a Video if its page is one. It also looks [a paper](#papers) up again.

**Delete** removes the item for everyone and cannot be undone.

### Papers

The page of an item of type **Paper** also says:

- its authors, the first three at most, and its year;
- where it was published, a journal or a conference, or which archive it is on, such as arXiv;
- **Retracted**, in a box under the title, if it was;
- its **BibTeX** entry, with a button to copy it. Browsers only allow the button over https or on the same machine; elsewhere, open **BibTeX** and select the text.

This comes from [OpenAlex](https://openalex.org), a free and open catalogue of research, within moments of adding the paper or of changing an item's type to Paper. Changing it to another type removes it.

Its **abstract** becomes the item's summary, when OpenAlex has it, in place of what délire read on the web page. A summary that somebody wrote stays. So does the one of a paper added before délire 0.4.0: to have the abstract instead, empty it, then press **Refresh**.

délire looks a paper up by the arXiv id or the DOI in its address, never by its title, which could bring another paper. Many publishers have the DOI in their addresses. Without one, délire says that the paper cannot be looked up: add its `https://doi.org/…` link instead.

OpenAlex often joins a preprint and its published version. The venue and the BibTeX of an arXiv link can then be those of the journal. When it does not join them, délire only knows the archive, even for a paper accepted at a conference.

**Refresh**, for editors, also asks OpenAlex again: for a paper added before délire 0.4.0, after a failed lookup, or to renew the details, since délire never checks again by itself. A paper retracted after its lookup does not show it until then.

!!! note "OpenAlex is told of every paper"

    délire sends OpenAlex the arXiv id or DOI of every item of type Paper added to the instance, from the server's address, with the administrator's [API key](../administration/users.md#papers) if there is one. It says nothing of who added it. There is no setting to turn this off. An arXiv link is a Paper unless you choose another type than Other or Feed entry when you add it, and so are those of a feed. To keep a link from OpenAlex, add it as an Article, for example.

## Archive

An item gets to your archive because you marked it Done or Not for me, or because it expired. **Unarchive** puts it back in your queue, with a fresh time to live. This only affects you.

## Keyboard shortcuts

| Key | Does |
|---|---|
| `j`, `k` | Next or previous item |
| `o` | Open the item; on its page, the original |
| `d` | Done, Not for me, Undo or Unarchive, whichever the item shows |
| `s` | Snooze, when it is offered |
| `f` | Add to favourites, or remove |
| `/` | Search |
| `?` | List the shortcuts |

In [One at a time](#one-at-a-time), `j` is Skip, `k` is Undo or Go back, up to the first item, and `o` opens the original.

## Make it yours

Under Settings, Preferences: layout (cards, dense list or grid), light or dark theme, colours, language and time zone. **Download my data** there gives you your lists and items as one JSON file.

On wide screens, the cat in the logo sleeps on one book, on two from 11 unread items, and on three from 31. It leaves during a [reading break](#taking-a-break).

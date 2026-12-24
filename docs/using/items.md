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

- **Done** archives the item. **Undo** shows for a few seconds.
- **★** makes it a favourite: worth keeping, more than merely read. It can be archived and still be a favourite.
- **Snooze**, in an item's last 3 days, gives it more time. On the item's page you can snooze it earlier, once that adds at least an hour. From the third time, the item says how many times you snoozed it; only you see that.

### Pick for me

The dice, next to the search box, picks what to read:

- **Surprise me** opens a random unread item.
- **I have** 5, 10, 20 or 40 minutes keeps what you can read in that time.

### Last call

Above your queue, délire says how many items expire this week. Click it to see them, soonest first, and decide:

- **Keep** gives an item more time, like Snooze. It is not there when a snooze would add less than an hour.
- **Let go** archives it as not for you. **Undo** shows for a few seconds: it puts the item back in your queue with a fresh time to live, so it leaves this page too.
- **Keep all** and **Let all go**, at the bottom, do it for every item on the page. Keep all is there when at least one item can be kept, and Let all go asks first.

An item of low importance only gets 5 days, so once kept it still expires this week, and stays in Last call.

To mark an item as read, open it and use **Done**.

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

**Refresh** reads the web page again to fill in what is missing, for instance when it could not be read at first. It overwrites nothing, but an item without a length, of type Other or Feed entry, becomes a Video if its page is one.

**Delete** removes the item for everyone and cannot be undone.

## Archive

An item gets to your archive because you marked it Done or Not for me, or because it expired. **Unarchive** puts it back in your queue, with a fresh time to live. This only affects you.

## Keyboard shortcuts

| Key | Does |
|---|---|
| `j`, `k` | Next or previous item |
| `o` | Open the item; on its page, the original |
| `d` | Done, Let go, Undo or Unarchive, whichever the item shows |
| `s` | Snooze or Keep, when it is offered |
| `f` | Add to favourites, or remove |
| `/` | Search |
| `?` | List the shortcuts |

## Make it yours

Under Settings, Preferences: layout (cards, dense list or grid), light or dark theme, colours, language and time zone. **Download my data** there gives you your lists and items as one JSON file.

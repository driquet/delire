# Feeds

## Read feeds into a list

A **source** is a feed that délire reads into a list. Owners add one from the list's **Sources** tab, with the address of an RSS, Atom or JSON feed, or of a site that names its feed.

- délire reads each source every hour, and its new entries become items of the list.
- The 5 newest entries are added first, older ones never. After that, at most 20 per hour.
- You choose the importance and the tags its items get. Importance starts at Low, so that a busy feed does not push down the rest.
- An entry is added once, even if its item is deleted later.
- Removing a source keeps the items it brought.

When a source cannot be read, the tab shows a "!" and the source says why. délire tries again every hour.

A list can have 100 sources. Feeds over 1 MB and feeds on a private network address are refused.

## Follow a list in a feed reader

From the list's **Follow** tab, create your feed address and copy it: it is shown once. The feed has the 50 items added last. It has nobody's status or notes, and reading it changes nothing in délire.

Anyone who has the address can read the feed without logging in, so keep it to yourself. If it leaks, **Replace** it. It also stops working when you leave the list.

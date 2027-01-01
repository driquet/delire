# Adding links

## From délire

Click **Add**, paste the address, choose the list and the importance, and say why it is worth reading if you like. délire reads the title, source, summary, length and image from the page. To set them yourself, open **More details**.

The length is a reading time estimated from the words on the page or, for a video, how long it lasts. Many sites say that a page is a video, and how long: YouTube, TED, Arte and PeerTube, for example. The type is then Video, unless you chose another. Some do not give the length, such as Vimeo or a live stream: the item has none unless you give it. If délire takes a video for a page to read, set its type to Video.

You need to be an editor or owner of the list.

An arXiv link gets the type **Paper** on its own, unless you chose another than Other or Feed entry. For any other scientific paper, choose **Paper** under **More details**. délire then finds [its authors, its abstract, where it was published, whether it was retracted, and its BibTeX](items.md#papers).

## From your phone

On Android:

1. Open your instance in Chrome. It has to be on https.
2. Choose **Add to home screen**, then **Install**.

délire then shows in the share sheet of other apps. Sharing a page opens the add form with the link filled in; nothing is added until you press **Add**.

Press and hold the délire icon for shortcuts: **Add**, **Surprise me**, which opens a random unread item, and [**Last call**](items.md#last-call).

## From your computer

Under Settings, Connections, drag the bookmarklet to your bookmarks bar. On any page, click it to open the add form with that page's address.

## From your browser's bookmarks

Export your bookmarks from the browser, or from a tool such as Pinboard or Karakeep, as an HTML file. Then, under Settings, Preferences, press **Import a file**, keep **Bookmarks** as the source, and choose the list and the importance they all get. Their time starts at the import, whatever their age: with importance Must, they never expire.

Titles and tags are kept; folders, descriptions and dates are not. No page is read, so items have no summary or image until you press **Refresh** on them.

An export of délire goes through the same page: see [Move to another instance](../administration/backup.md#move-to-another-instance).

## From feeds, scripts and agents

- [Sources](feeds.md#read-feeds-into-a-list) add the new entries of a feed.
- The [REST API](../integrations/api.md) adds items from a script.
- An [agent](agents.md) can look for things worth reading and add them, and review what your feeds bring.

## The same link twice

A list has each page once. Adding a link it already has shows the existing item, unchanged, even if you archived it. délire sees through the usual differences between addresses, such as tracking parameters, or the many forms of a YouTube or arXiv link.

The same page can be in several lists.

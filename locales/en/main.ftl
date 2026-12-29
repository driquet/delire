nav-about = About
home-title = Unread
home-empty = Nothing to read yet.
home-welcome = Welcome! Your queue fills up with the links you save to read later.
home-welcome-add = Add a link
home-welcome-import = Import bookmarks or a délire export
about-title = About
about-tagline = A self-hosted reading queue that cleans itself.
about-name = The name is a French pun: “délire” is a frenzy, “dé-lire” is to un-read.
about-version = Version
about-licence = Licence
about-source = Source code
about-by = by
nav-settings = Settings
nav-logout = Log out
default-list-name = Reading
tagline = A reading queue that cleans itself.
setup-title = Set up délire
setup-intro = Create the first account: the administrator, who manages users and settings.
setup-intro-oidc = The first account is the administrator, who manages users and settings.
setup-submit = Create account
login-title = Log in
login-submit = Log in
login-oidc = Log in with SSO
login-or = or
login-ask = Already have an account?
signup-ask = New here?
email-hint = Only you, the owners of your lists and administrators see it.
password-hint = At least 8 characters.
field-email = Email
field-password = Password
field-password-repeat = Repeat the password
field-display-name = Display name
field-language = Language
field-layout = Layout
field-theme = Theme
field-palette = Colours
field-timezone = Timezone
field-current-password = Current password
field-new-password = New password
layout-cards = Cards
layout-dense = Dense list
layout-grid = Grid
theme-system = System
theme-light = Light
theme-dark = Dark
settings-title = Settings
settings-preferences = Preferences
settings-password = Password
settings-sessions = Active sessions
settings-save = Save
settings-change-password = Change password
session-current = this session
session-revoke = Revoke
session-started = Started
session-last-seen = last seen
session-unknown-device = Unknown device
settings-tokens = API tokens
settings-bookmarklet = Bookmarklet
bookmarklet-hint = Drag this button to your bookmarks bar. On any page, click it to add that page.
bookmarklet-name = Add to { $name }
token-name = Name
token-expires-in-days = Expires after (days, blank for never)
token-create = Create token
token-created = Your new token. Copy it now: it will not be shown again.
token-connect = Connect an agent
token-connect-hint = For an agent that reads MCP servers from a JSON file. It holds your new token, so keep it private.
token-connect-docs = How to connect an agent
token-connect-skill = A skill that teaches it to use délire
token-created-at = Created
token-last-used = last used
token-never-used = never used
token-expires = expires
token-never-expires = never expires
token-none = No tokens yet.
error-token-name = Token names are 1 to 100 characters.
error-token-expiry = Expiry is a number of days from 1 to 3650, or blank for never.
error-login = Wrong email or password.
error-oidc = Single sign-on failed. Try again, or ask your administrator.
error-oidc-group = Your account is not in a group allowed to use this instance.
error-oidc-no-account = You have no account here. Ask your administrator for one.
error-oidc-disabled = Your account is disabled.
error-oidc-email = Your identity provider sent no email address délire can use.
error-oidc-email-taken = Another account already has your email. Ask your administrator.
error-rate-limited = Too many attempts. Try again later.
error-email = That is not an email address.
error-password-repeat = The two passwords are not the same.
error-password-short = Passwords need at least 8 characters.
error-current-password = The current password is wrong.
error-display-name = Display names are 1 to 100 characters.
error-timezone = Unknown timezone. Use a name like Europe/Paris.
add-title = Add an item
add-submit = Add
add-more = More details
add-busy = Adding…
add-url-hint = Title, summary and length are read from the page.
add-from-page = Read from the page
importance-hint = expires, if unread, after
importance-never = never
importance-edit-hint = A new importance counts from the day the item was added.
why-placeholder = What makes it worth reading?
field-url = URL
field-title = Title
field-type = Type
field-source = Source
field-importance = Importance
field-why = Why
field-summary = Summary
item-why-by = Why, by { $name }
field-tags = Tags (comma-separated)
field-read-minutes = Length (minutes)
importance-must = Must
importance-high = High
importance-normal = Normal
importance-low = Low
type-article = Article
type-paper = Paper
type-post = Post
type-video = Video
type-rss = Feed entry
type-other = Other
sort-label = Sort by
sort-score = Score
sort-importance = Rank
sort-date = Date added
read-minutes = { $n }{ "\u00A0" }min
video-minutes = { $n }{ "\u00A0" }min video
expires-in = { $n ->
    [one] expires in 1 day
   *[other] expires in { $n } days
}
expires-in-hours = { $n ->
    [one] expires in 1 hour
   *[other] expires in { $n } hours
}
countdown-days = { $n } d
countdown-hours = { $n } h
item-snooze = Snooze
item-snoozed = snoozed { $n } times
last-call-title = Last call
last-call-empty = Nothing expires soon.
last-call-snooze-all = Snooze all
last-call-archive-all = Archive all
last-call-ask-title = Archive all of these?
last-call-ask = The items on this page go to your archive as “Not for me”, in every list of yours that has them. You can still unarchive them there, one by one. This only affects you.
last-call-snoozed = { $n ->
    [0] Nothing changed.
    [one] 1 item snoozed.
   *[other] { $n } items snoozed.
}
last-call-archived = { $n ->
    [0] Nothing changed.
    [one] 1 item archived.
   *[other] { $n } items archived.
}
error-snooze-must = A must item never expires: there is nothing to snooze.
summary-unread = { $n } unread
summary-expiring = { $n ->
    [one] 1 expires soon
   *[other] { $n } expire soon
}
summary-read = { $n } read this week
fits-label = I have
fits-unit = min
fits-any = No limit
fits-taken = { $taken } of { $minutes }{ "\u00A0" }min
fits-no-length = { $n ->
    [one] 1 item without a length left out
   *[other] { $n } items without a length left out
}
fits-nothing = { $n ->
    [one] Nothing fits in 1 minute.
   *[other] Nothing fits in { $n } minutes.
}
item-edit = Edit
item-edit-title = Edit item
item-save = Save
item-move = Move
item-move-hint = Everyone on the new list will see it, with the statuses, favourites and notes of members on both lists. Members who are only on this one will no longer see it.
item-refresh = Refresh
item-refresh-hint = Reads the web page again to fill in what is missing, and looks a paper up again. Nothing you wrote is overwritten.
item-refresh-busy = Reading…
item-refresh-failed = Not refreshed. Try again.
refresh-filled = Filled in: { $fields }.
refresh-length = length
refresh-thumbnail = thumbnail
refresh-nothing = Nothing new to fill in.
refresh-no-page = The page could not be read.
refresh-no-image = The image could not be read.
refresh-no-paper = The paper could not be looked up.
item-delete = Delete
item-delete-title = Delete this item?
item-delete-warning = It is deleted for everyone on the list, with their statuses, favourites and notes. This cannot be undone.
error-url = Enter an http or https URL.
error-title = Titles are 1 to 500 characters.
error-too-long = One of the fields is too long.
error-tags = At most 20 tags, each up to 50 characters.
error-read-minutes = The length is a whole number of minutes, up to 10000.
error-image-url = The image URL must be an http or https URL.
nav-browse = Browse
browse-title = Browse
browse-empty = No items match.
status-unread = Unread
status-archived = Archived
reason-read = Read
reason-not-interesting = Not for me
reason-expired = Expired
item-new = New
item-done = Done
item-not-interesting = Not for me
item-unarchive = Unarchive
item-archived = Archived
item-archived-in = Archived in { $n } lists
item-also-in = also in { $lists }
item-copies = also in
item-copies-hint = Done, Not for me, Unarchive, Snooze and ★ count in every list of yours that has this link. Your note stays on this item.
item-undo = Undo
filter-q = Search
filter-submit = Search
error-filter = Invalid updated_since date or include value.
error-status = The status is archived with a reason, read or not_interesting, or unread to unarchive or snooze.
item-favourite = Favourite
item-open = Open
item-added = Added by { $name } { $ago }
item-expires-on = expires on { $date }
item-more-from = More from { $source }
item-feedback = What did you think?
note-title = My note
note-placeholder = For you, and for whoever curates the list
note-save = Save note
note-saving = Saving…
note-saved = Note saved.
note-failed = Not saved. Try again.
members-title = Members
lists-title = Lists
lists-mine = My lists
lists-shared = Shared lists
lists-label = List
lists-all = All lists
lists-none = No lists yet.
home-no-lists = You have no lists. Create one to start your queue.
field-list = List
field-list-name = Name
field-description = Description
field-icon = Icon
list-create = Create list
list-general = General
list-follow = Follow
list-settings-open = List settings
list-queue = Open queue
list-ttl-hint = How long an unread item stays before it expires, by importance. Blank uses the instance default. A change applies to items added afterwards.
focus-title = Focus
focus-hint = What to look for in this list for a while, on top of its description. Every member sees it. It ends on its own, after its last day.
focus-text = What to look for
focus-last-day = Last day
focus-until = Last day: { $date }
focus-add = Set a focus
focus-change = Change
focus-change-title = Change this focus
focus-end = End
focus-end-title = End this focus now?
focus-end-warning = Its text is not kept.
list-delete = Delete this list…
list-delete-warning = Deleting the list also deletes its items, everyone's statuses, favourites and notes. This cannot be undone.
list-delete-confirm = Delete the list for good
permission-viewer = Viewer
permission-editor = Editor
permission-owner = Owner
member-you = you
member-permission = Permission
member-add = Add member
member-add-hint = Viewers read and keep their own queue; editors also add, edit and delete items; owners also manage members and the list.
member-remove = Remove
member-leave = Leave
add-forbidden = You need to be an editor to add items here.
alert-dismiss = Dismiss
alert-added-to-list = { $actor } added you to { $list }.
alert-added = Added to { $list }: { $title }
alert-already-in-list = Already in { $list }.
alert-moved = Moved to { $list }.
alert-not-moved = Not moved: { $list } already has this link.
error-no-such-user = No user has that email.
error-already-member = That user is already a member.
error-not-member = That user is not a member of this list.
error-last-owner = A list keeps at least one owner: make someone else owner first.
error-list-name = List names are 1 to 100 characters.
error-list-description = Descriptions are up to 5000 characters.
error-ttl = Times to live are a number of days from 1 to 3650, or blank for the default.
error-focus-text = Say what to look for, in 1 to 500 characters.
error-focus-day = Give the last day as YYYY-MM-DD, from today to a year from now.
error-list-icon = List icons are chosen among the names the API documentation gives, or none.
error-list = No such list.
error-move-forbidden = You cannot add items to that list.
error-move-conflict = That list already holds this URL.
nav-favourites = Favourites
nav-archive = Archive
favourites-title = Favourites
archive-title = Archive
sort-archived = Date archived
sort-expires = Expires first
search-unknown = Unknown filters, ignored:
search-help-title = Search filters
search-help-words = Words match the title, URL, source or tags; all must match. Quotes keep a phrase.
search-help-not = A - before a word or filter excludes what it matches.
search-help-status = My status
search-help-fav = My favourites
search-help-note = Has a note of mine
search-help-why = Has a why
search-help-new = Added by others since my previous visit
search-help-reason = Why it left my queue
search-help-importance = Importance
search-help-type = Type (rss: feed entry)
search-help-tag = Tag
search-help-tagged = Has at least one tag
search-help-in-title = Title contains
search-help-url = URL contains
search-help-source = Source contains
search-help-by = Display name of who added it contains
search-help-age = Added less than 7 days ago, more than 2 weeks ago (h: hours, d: days, w: weeks)
search-help-expires = Unread, and leaves my queue in less than 7 days, in more than 2 weeks (h: hours, d: days, w: weeks)
search-help-length = Takes less, or more, than 20 minutes
search-help-fits = What to read in 20 minutes: the best ranked items that fit together, among those the rest of the search finds
error-search = Unknown filters:
nav-unread = Unread
nav-tags = Tags
nav-lists-manage = Manage lists
nav-menu = Menu
nav-account = Account
tags-title = Tags
tags-empty = No tags yet. Tag an item when you add or edit it, and find it again from here.
tags-hint = The number is how many items have the tag, archived ones included.
tags-filter = Find a tag
tags-top = Most used
tags-all = All tags
tags-no-match = No tag matches.
tags-items = { $n ->
    [one] 1 item
   *[other] { $n } items
}
pick-title = Pick for me
random = Surprise me
random-title = A random unread item
one-title = One at a time
one-leave = Back to the queue
one-left = { $n } left
one-archived = Archived: { $title }
one-kept = Still unread: { $title }
one-back = Go back
one-skip = Skip
one-end = That was the last one.
search-options = Filters
nav-admin = Admin
admin-title = Administration
admin-users = Users
admin-settings = General
role-admin = Admin
role-user = User
field-role = Role
login-method-password = Password
login-method-oidc = SSO
login-method-both = Password and SSO
login-method-none = API tokens only
user-disabled = Disabled
user-never-active = never active
user-lists = { $n ->
    [one] 1 list
   *[other] { $n } lists
}
user-items = { $n ->
    [one] 1 item added
   *[other] { $n } items added
}
user-create-title = New user
user-create = Create user
user-password-optional = Password (optional)
user-create-hint = Without a password, the user cannot log in with one: that suits an agent, which uses API tokens.
user-login-method = Logs in with
user-created = Created
user-last-active = Last active
user-role-from-groups = This user's groups set their role again each time they log in through SSO.
user-sessions = { $n ->
    [one] 1 active session.
   *[other] { $n } active sessions.
}
user-logout = Log out everywhere
user-logout-hint = Their API tokens keep working.
user-disable = Disable
user-disable-hint = Ends their sessions and stops their API tokens at once. Their lists, items and statuses are kept, and you can re-enable them later.
user-enable = Re-enable
user-enable-hint = They can log in again, and their API tokens work again.
user-delete = Delete this user…
user-delete-warning = This deletes their statuses, favourites, notes, sessions and API tokens. Items they added to shared lists stay, attributed to a deleted user. This cannot be undone; to keep a way back, disable them instead.
user-delete-lists = { $n ->
    [one] 1 list that nobody else is on will be deleted with its items.
   *[other] { $n } lists that nobody else is on will be deleted with their items.
}
user-delete-handover = { $n ->
    [one] 1 shared list that they alone own will pass to another member.
   *[other] { $n } shared lists that they alone own will each pass to another member.
}
user-delete-confirm = Delete the user for good
user-deleted = a deleted user
instance-name = Instance name
instance-signup = Open sign-up
instance-signup-no-local = This has no effect here: password login is turned off in the configuration.
instance-ttl-hint = How long an unread item stays before it expires, by importance, on lists that do not set their own. A change applies to items added afterwards.
instance-snooze = Snooze
instance-snooze-hint = How long a snoozed item stays before it expires. Blank gives it a fresh time to live, by importance.
instance-session = Stay logged in for
instance-session-hint = Blank uses the server configuration. A change applies to later logins.
signup-title = Create an account
alert-now-owner = You now own { $list }: its previous owner's account was deleted.
error-email-taken = Another account already has that email.
error-last-admin = This is the only active admin: make someone else an admin first.
error-instance-name = Instance names are 1 to 50 characters.
error-default-ttl = Times to live are a number of days from 1 to 3650.
error-duration = Durations are a number of days from 1 to 3650, or blank for the default.
settings-security = Security
settings-connections = Connections
settings-saved = Saved.
break-title = Reading break
break-hint = Your items wait while you are away, instead of expiring. What is added meanwhile starts its time when you are back. The others see no change.
break-back-on = Back on
break-start = Start the break
break-change = Change
break-end = End the break
break-on = On a break until { $date }
error-break-date = Give the day you are back as YYYY-MM-DD, from tomorrow to a year from now.
settings-export = Export
export-hint = Your lists and those shared with you, with all their items and your own statuses, favourites and notes, in one JSON file. Another délire can import it.
export-download = Download my data
import-title = Import
import-hint = A délire export brings back its lists, items and feeds, with your statuses, favourites and notes. A bookmarks file adds its links to one list. A link the list already has is left as it is.
import-open = Import a file
import-source = Source
import-bookmarks = Bookmarks
import-delire-hint = The export brings back its own lists, items and feeds, with your statuses, favourites and notes.
import-no-list = Bookmarks go into a list, and you have none that you can add to.
import-file = File
import-file-hint = Up to 20 MB. A link the list already has is left as it is.
import-submit = Import
import-busy = Importing…
import-done = Imported
import-created = new list
import-nothing = This file has no list.
import-read-only = nothing imported: you can only read this list
import-added = { $n } added
import-known = { $n } already there
import-sources = { $n ->
    [one] 1 feed added
   *[other] { $n } feeds added
}
import-invalid = { $n } could not be imported
error-import-file = This is neither a délire export nor a bookmarks file.
error-import-is-bookmarks = This is a bookmarks file. Choose Bookmarks as the source.
error-import-is-delire = This is a délire export. Choose délire as the source.
error-import-newer = This file was written by délire { $version }, which is newer. Update this instance first.
error-import-large = This file is over 20 MB.
error-import-list = Choose the list that the bookmarks go into.
session-device = { $browser } on { $system }
token-new = New token
token-revoke-title = Revoke { $name }?
token-revoke-warning = Anything that uses this token stops working at once. This cannot be undone.
cancel = Cancel
ok = OK
instance-expiry = Expiry
instance-sessions = Sessions
instance-signup-hint = Anyone can create an account from the login page.
days = days
time-now = just now
time-ago = { $span } ago
time-in = in { $span }
span-minutes = { $n ->
    [one] { $n } minute
   *[other] { $n } minutes
}
span-hours = { $n ->
    [one] { $n } hour
   *[other] { $n } hours
}
span-days = { $n ->
    [one] { $n } day
   *[other] { $n } days
}
span-months = { $n ->
    [one] { $n } month
   *[other] { $n } months
}
span-years = { $n ->
    [one] { $n } year
   *[other] { $n } years
}
list-new = New list
list-description-hint = What the list is for, and instructions for those who curate it, such as where to look.
list-description-whole = Full description
list-members = { $n } members
member-remove-title = Remove { $name }?
member-remove-warning = They lose access to this list. Their statuses, favourites and notes on it are deleted for good.
member-leave-title = Leave { $list }?
member-leave-warning = You lose access to this list. Your statuses, favourites and notes on it are deleted for good. To come back, an owner has to add you again.
shortcuts-title = Keyboard shortcuts
shortcuts-move = Next or previous item
shortcuts-open = Open the item; on its page, the original
shortcuts-done = Done, Not for me, Undo or Unarchive, whichever the item shows
shortcuts-snooze = Snooze, when it is offered
shortcuts-favourite = Add to my favourites, or remove
shortcuts-search = Search
shortcuts-help = These shortcuts
icon-none = None
icon-book-open = Book
icon-newspaper = Newspaper
icon-graduation-cap = Graduation cap
icon-languages = Languages
icon-lightbulb = Light bulb
icon-brain = Brain
icon-flask-conical = Flask
icon-rocket = Rocket
icon-bot = Robot
icon-cpu = Chip
icon-code = Code
icon-terminal = Terminal
icon-database = Database
icon-shield = Shield
icon-globe = Globe
icon-rss = Feed
icon-video = Video
icon-headphones = Headphones
icon-eighth-notes = Music notes
icon-camera = Camera
icon-palette = Paint palette
icon-gamepad-2 = Game controller
icon-chef-hat = Chef's hat
icon-plane = Plane
icon-car = Car
icon-mountain = Mountain
icon-dumbbell = Dumbbell
icon-stethoscope = Stethoscope
icon-leaf = Leaf
icon-paw-print = Paw print
icon-house = House
icon-wrench = Wrench
icon-users = People
icon-heart = Heart
icon-star = Star
icon-briefcase = Briefcase
icon-chart-line = Line chart
icon-coins = Coins
icon-landmark = Building with columns
icon-scale = Scales
icon-map = Map
icon-calendar = Calendar
icon-clapperboard = Clapperboard
icon-telescope = Telescope
icon-puzzle = Puzzle piece
icon-shopping-cart = Shopping cart
icon-coffee = Cup of coffee
icon-baby = Baby
icon-cloud-sun = Sun and cloud
icon-pen-tool = Pen nib

feed-title = Follow this list in a feed reader
feed-hint = Your own address for this list's newest items. Anyone who has it can read them without logging in: keep it to yourself. Nobody's notes are in it, and reading there archives nothing here.
feed-address = Your feed address
feed-created-at = Created
feed-create = Create an address
feed-created = Your feed address. Copy it now: it will not be shown again.
feed-replace = Replace
feed-replace-title = Replace this address?
feed-replace-warning = The current address stops working at once. You get a new one to give your feed reader.
feed-remove = Remove
feed-remove-title = Remove this address?
feed-remove-warning = It stops working at once, and feed readers that use it no longer get this list.

sources-title = Sources
sources-failing = A source has a problem
sources-hint = Feeds délire reads for you every hour: their new entries become items of this list. Only its owners see this.
source-add = Add a source
source-url = Address of the feed, or of its site
source-url-hint = The 5 newest entries are added first, older ones never. After that, at most 20 per hour.
source-busy = Reading the feed…
source-checked = Checked
source-waiting = { $n ->
    [one] 1 entry about to be added
   *[other] { $n } entries about to be added
}
source-last = { $n ->
    [one] Last item to leave the queue
   *[other] Last { $n } items to leave the queue
}
source-read = { $n } read
source-not-interesting = { $n } not for me
source-expired = { $n } expired
source-favourite = { $n ->
    [one] 1 favourite
   *[other] { $n } favourites
}
source-ignored = Nobody has read any of these items.
source-change = Change
source-change-hint = For the next entries. Items already in the list do not change.
source-remove = Remove
source-remove-title = Remove { $name }?
source-remove-warning = délire stops reading this feed. The items it brought stay in the list.
source-unreachable = Could not reach this address.
source-http = The site answered with an error.
source-too-large = This feed is too large: over 1 MB.
source-not-a-feed = No feed found at this address.
error-source-known = This feed is already a source of this list.
error-source-many = A list has at most 100 sources.
error-source-gone = You can no longer add sources to this list.
nav-guide = Guide
guide-back = Back
guide-next = Next
guide-skip = Skip
guide-place = Screen { $n } of { $total }
guide-expiry-title = Your queue cleans itself
guide-expiry-text = Unread links do not pile up. Importance decides how long each one stays; then it moves to your Archive, never deleted.
guide-stays = stays
guide-then = Then: Archive
guide-kept = kept, not deleted
guide-add-title = Add links from anywhere
guide-add-text = Press Add and paste an address. On your computer, use the bookmarklet from Settings, Connections. On an Android phone, install délire as an app, then share pages to it.
guide-computer = computer
guide-share = Share, then délire
guide-feedback-title = Say what was worth it
guide-feedback-text = Done, Not for me or ★. The other members of a list see it, so whoever adds links learns what lands.
guide-example-link = Why cats sleep so much
guide-lists-title = One list per topic
guide-lists-text = You start with one list, { default-list-name }. Make as many as you like, each with its own icon and expiry times.
guide-example-science = Science
guide-example-recipes = Recipes
guide-sharing-title = Read together
guide-sharing-text = Add people to a list as viewers, editors or owners. Everyone has their own queue: a link you archive stays in theirs.
guide-you = You
guide-feeds-title = Feeds in, feeds out
guide-feeds-text = A list can read RSS feeds for you, and you can follow any list from your own feed reader.
guide-feeds-in = Blogs, news
guide-feeds-list = Your list
guide-feeds-out = Feed reader

stats-title = Statistics
stats-mine = My statistics
stats-mine-text = Only about you: what came into your queue, and what you did with it. For all the members of a list together, open the list’s page.
stats-period = Period
stats-last-month = Last month
stats-last-quarter = Last quarter
stats-last-year = Last year
stats-days = From { $from } to { $to }
stats-choose = Choose the days
stats-i-read = I read
stats-how = How items count
stats-hint-bars = The first bar is what came in, the second what left your queue. What you read may have come in before this period.
stats-from = From
stats-to = To
stats-show = Show
stats-in = Came in
stats-hours = { $n }{ "\u00A0" }h
stats-far-more = At least 3 times as many came in as I read
stats-empty = Nothing came in or left your queue in this period.
stats-unknown = The hours leave out items without a length: { $in } of those that came in, { $read } of those read.
stats-hint-now = Items count by where they stand now: one you put back in your queue is no longer read or expired.
stats-hint-links = A link in several lists counts in each, but once in all lists.
stats-hint-favourites = Stars have no date: favourites are among the items counted here.
list-stats-hint = Since { $since }, for all members together. Each item counts once: as read if anyone read it, else as not for me if anyone said so, else as expired once it has for everyone. Favourites are among these items and those added since.
error-period = Give days as YYYY-MM-DD, the first not after the last.
error-since = Invalid since date.
paper-title = Paper details
paper-venue = Published in: { $venue }
paper-archive = On { $venue }, an archive. It may also have been published elsewhere.
paper-no-venue = OpenAlex does not say where it was published.
paper-retracted = Retracted: this paper was withdrawn after it was published, according to OpenAlex.
paper-no-id = It cannot be looked up: its address has no arXiv id or DOI.
paper-never = Not looked up yet.
paper-waiting = Being looked up on OpenAlex. Load the page again in a moment.
paper-not-found = Not found: OpenAlex has no paper with the DOI { $doi }.
paper-failed = The lookup failed: OpenAlex did not answer as expected.
paper-copy = Copy BibTeX
paper-copied = Copied.
paper-not-copied = Not copied. Open BibTeX and select the text.
instance-papers = Papers
instance-openalex-key = OpenAlex API key
instance-openalex-hint = délire asks OpenAlex about every paper added: its authors, abstract and venue, whether it was retracted, its BibTeX. It works without a key; a free one raises the limits.
instance-openalex-set = A key is set. Type another to replace it.
instance-openalex-test = Test the key
openalex-key-works = The key works.
openalex-key-refused = OpenAlex refuses this key.
openalex-key-untested = The key could not be tested: OpenAlex did not answer as expected.
openalex-key-removed = Key removed.
instance-openalex-remove = Remove the key
error-openalex-key = An OpenAlex key has up to 200 characters and no spaces.

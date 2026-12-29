nav-about = À propos
home-title = Non lus
home-empty = Rien à lire pour l'instant.
home-welcome = Bienvenue ! Votre file se remplit des liens que vous gardez pour plus tard.
home-welcome-add = Ajouter un lien
home-welcome-import = Importer des favoris ou un export de délire
about-title = À propos
about-tagline = Une file de lecture auto-hébergée qui se vide toute seule.
about-name = Délire, ou « dé-lire » : le contraire d’empiler des lectures.
about-version = Version
about-licence = Licence
about-source = Code source
about-by = par
nav-settings = Réglages
nav-logout = Se déconnecter
default-list-name = À lire
tagline = Une file de lecture qui se vide toute seule.
setup-title = Configurer délire
setup-intro = Créez le premier compte : l’administrateur, qui gère les utilisateurs et les réglages.
setup-intro-oidc = Le premier compte est l’administrateur, qui gère les utilisateurs et les réglages.
setup-submit = Créer le compte
login-title = Connexion
login-submit = Se connecter
login-oidc = Se connecter avec le SSO
login-or = ou
login-ask = Déjà un compte ?
signup-ask = Pas encore de compte ?
email-hint = Visible seulement par vous, les propriétaires de vos listes et les administrateurs.
password-hint = Au moins 8 caractères.
field-email = E-mail
field-password = Mot de passe
field-password-repeat = Répétez le mot de passe
field-display-name = Nom affiché
field-language = Langue
field-layout = Présentation
field-theme = Thème
field-palette = Couleurs
field-timezone = Fuseau horaire
field-current-password = Mot de passe actuel
field-new-password = Nouveau mot de passe
layout-cards = Cartes
layout-dense = Liste dense
layout-grid = Grille
theme-system = Système
theme-light = Clair
theme-dark = Sombre
settings-title = Réglages
settings-preferences = Préférences
settings-password = Mot de passe
settings-sessions = Sessions actives
settings-save = Enregistrer
settings-change-password = Changer le mot de passe
session-current = cette session
session-revoke = Révoquer
session-started = Ouverte
session-last-seen = activité
session-unknown-device = Appareil inconnu
settings-tokens = Jetons d'API
settings-bookmarklet = Bookmarklet
bookmarklet-hint = Glissez ce bouton dans votre barre de favoris. Sur n'importe quelle page, cliquez dessus pour l'ajouter.
bookmarklet-name = Ajouter à { $name }
token-name = Nom
token-expires-in-days = Expire après (jours, vide pour jamais)
token-create = Créer un jeton
token-created = Votre nouveau jeton. Copiez-le maintenant : il ne sera plus affiché.
token-connect = Connecter un agent
token-connect-hint = Pour un agent qui lit ses serveurs MCP dans un fichier JSON. Cette configuration contient votre nouveau jeton : gardez-la pour vous.
token-connect-docs = Comment connecter un agent
token-connect-skill = Un skill qui lui apprend à utiliser délire
token-created-at = Créé
token-last-used = dernière utilisation
token-never-used = jamais utilisé
token-expires = expire
token-never-expires = n'expire jamais
token-none = Aucun jeton pour l'instant.
error-token-name = Les noms de jeton font de 1 à 100 caractères.
error-token-expiry = L'expiration est un nombre de jours de 1 à 3650, ou vide pour jamais.
error-login = E-mail ou mot de passe incorrect.
error-oidc = La connexion SSO a échoué. Réessayez, ou demandez à votre administrateur.
error-oidc-group = Votre compte n'est dans aucun groupe autorisé à utiliser cette instance.
error-oidc-no-account = Vous n'avez pas de compte ici. Demandez-en un à votre administrateur.
error-oidc-disabled = Votre compte est désactivé.
error-oidc-email = Votre fournisseur d'identité n'a pas envoyé d'adresse e-mail utilisable par délire.
error-oidc-email-taken = Un autre compte a déjà votre adresse e-mail. Demandez à votre administrateur.
error-rate-limited = Trop de tentatives. Réessayez plus tard.
error-email = Ce n'est pas une adresse e-mail.
error-password-repeat = Les deux mots de passe sont différents.
error-password-short = Les mots de passe doivent faire au moins 8 caractères.
error-current-password = Le mot de passe actuel est incorrect.
error-display-name = Les noms affichés font de 1 à 100 caractères.
error-timezone = Fuseau horaire inconnu. Utilisez un nom comme Europe/Paris.
add-title = Ajouter un élément
add-more = Plus de détails
add-busy = Ajout…
add-url-hint = Le titre, le résumé et la durée sont lus sur la page.
add-from-page = Lu sur la page
importance-hint = expire, si non lu, après
importance-never = jamais
importance-edit-hint = Une nouvelle importance compte à partir du jour de l'ajout.
why-placeholder = Pourquoi le lire ?
add-submit = Ajouter
field-url = URL
field-title = Titre
field-type = Type
field-source = Source
field-importance = Importance
field-why = Pourquoi
field-summary = Résumé
item-why-by = Pourquoi, par { $name }
field-tags = Étiquettes (séparées par des virgules)
field-read-minutes = Durée (minutes)
importance-must = Incontournable
importance-high = Haute
importance-normal = Normale
importance-low = Basse
type-article = Article
type-paper = Publication
type-post = Billet
type-video = Vidéo
type-rss = Entrée de flux
type-other = Autre
sort-label = Trier par
sort-score = Score
sort-importance = Rang
sort-date = Date d'ajout
read-minutes = { $n }{ "\u00A0" }min
video-minutes = vidéo de { $n }{ "\u00A0" }min
expires-in = { $n ->
    [one] expire dans 1 jour
   *[other] expire dans { $n } jours
}
expires-in-hours = { $n ->
    [one] expire dans 1 heure
   *[other] expire dans { $n } heures
}
countdown-days = { $n } j
countdown-hours = { $n } h
item-snooze = Repousser
item-snoozed = repoussé { $n } fois
last-call-title = Dernier appel
last-call-empty = Rien n’expire bientôt.
last-call-snooze-all = Tout repousser
last-call-archive-all = Tout archiver
last-call-ask-title = Archiver tous ces éléments ?
last-call-ask = Les éléments de cette page vont dans vos archives comme « Pas pour moi », dans toutes vos listes où ils se trouvent. Vous pourrez encore les désarchiver, un par un. Cela ne concerne que vous.
last-call-snoozed = { $n ->
    [0] Rien n’a changé.
    [one] { $n } élément repoussé.
   *[other] { $n } éléments repoussés.
}
last-call-archived = { $n ->
    [0] Rien n’a changé.
    [one] { $n } élément archivé.
   *[other] { $n } éléments archivés.
}
error-snooze-must = Un incontournable n'expire jamais : rien à repousser.
summary-unread = { $n ->
    [one] { $n } non lu
   *[other] { $n } non lus
}
summary-expiring = { $n ->
    [one] { $n } expire bientôt
   *[other] { $n } expirent bientôt
}
summary-read = { $n ->
    [one] { $n } lu cette semaine
   *[other] { $n } lus cette semaine
}
fits-label = J’ai
fits-unit = min
fits-any = Sans limite
fits-taken = { $taken }{ "\u00A0" }min sur { $minutes }
fits-no-length = { $n ->
    [one] { $n } élément sans durée laissé de côté
   *[other] { $n } éléments sans durée laissés de côté
}
fits-nothing = { $n ->
    [one] Rien ne tient en { $n } minute.
   *[other] Rien ne tient en { $n } minutes.
}
item-edit = Modifier
item-edit-title = Modifier l'élément
item-save = Enregistrer
item-move = Déplacer
item-move-hint = Tous les membres de la nouvelle liste le verront, avec les statuts, favoris et notes des membres des deux listes. Ceux qui ne sont que dans celle-ci ne le verront plus.
item-refresh = Actualiser
item-refresh-hint = Relit la page web pour compléter ce qui manque, et recherche à nouveau une publication. Rien de ce que vous avez écrit n'est remplacé.
item-refresh-busy = Lecture…
item-refresh-failed = Non actualisé. Réessayez.
refresh-filled = Complété : { $fields }.
refresh-length = durée
refresh-thumbnail = vignette
refresh-nothing = Rien de nouveau à compléter.
refresh-no-page = La page n'a pas pu être lue.
refresh-no-image = L'image n'a pas pu être lue.
refresh-no-paper = La publication n'a pas pu être recherchée.
item-delete = Supprimer
item-delete-title = Supprimer cet élément ?
item-delete-warning = Il est supprimé pour tous les membres de la liste, avec leurs statuts, favoris et notes. Cette action est irréversible.
error-url = Saisissez une URL http ou https.
error-title = Les titres font de 1 à 500 caractères.
error-too-long = Un des champs est trop long.
error-tags = 20 étiquettes au plus, de 50 caractères chacune au plus.
error-read-minutes = La durée est un nombre entier de minutes, jusqu'à 10000.
error-image-url = L'URL de l'image doit être une URL http ou https.
nav-browse = Parcourir
browse-title = Parcourir
browse-empty = Aucun élément ne correspond.
status-unread = Non lu
status-archived = Archivé
reason-read = Lu
reason-not-interesting = Pas pour moi
reason-expired = Expiré
item-new = Nouveau
item-done = Lu
item-not-interesting = Pas pour moi
item-unarchive = Désarchiver
item-archived = Archivé
item-archived-in = Archivé dans { $n } listes
item-also-in = aussi dans { $lists }
item-copies = aussi dans
item-copies-hint = Lu, Pas pour moi, Désarchiver, Repousser et ★ comptent dans toutes vos listes où ce lien se trouve. Votre note reste sur cet élément.
item-undo = Annuler
filter-q = Rechercher
filter-submit = Rechercher
error-filter = Date updated_since ou valeur include invalide.
error-status = Le statut est archived avec une raison, read ou not_interesting, ou unread pour désarchiver ou repousser.
item-favourite = Favori
item-open = Ouvrir
item-added = Ajouté par { $name } { $ago }
item-expires-on = expire le { $date }
item-more-from = Plus de { $source }
item-feedback = Qu'en avez-vous pensé ?
note-title = Ma note
note-placeholder = Pour vous, et pour qui gère la liste
note-save = Enregistrer la note
note-saving = Enregistrement…
note-saved = Note enregistrée.
note-failed = Non enregistré. Réessayez.
members-title = Membres
lists-title = Listes
lists-mine = Mes listes
lists-shared = Listes partagées
lists-label = Liste
lists-all = Toutes les listes
lists-none = Aucune liste pour l'instant.
home-no-lists = Vous n'avez aucune liste. Créez-en une pour commencer votre file.
field-list = Liste
field-list-name = Nom
field-description = Description
field-icon = Icône
list-create = Créer la liste
list-general = Général
list-follow = Suivre
list-settings-open = Réglages de la liste
list-queue = Voir la file
list-ttl-hint = Combien de temps un élément non lu reste avant d'expirer, selon l'importance. Vide : valeur par défaut de l'instance. Un changement s'applique aux éléments ajoutés ensuite.
focus-title = Focus
focus-hint = Ce qu’il faut chercher pour cette liste pendant un temps, en plus de sa description. Tous les membres le voient. Il se termine tout seul, après son dernier jour.
focus-text = Ce qu’il faut chercher
focus-last-day = Dernier jour
focus-until = Dernier jour : { $date }
focus-add = Définir un focus
focus-change = Modifier
focus-change-title = Modifier ce focus
focus-end = Terminer
focus-end-title = Terminer ce focus maintenant ?
focus-end-warning = Son texte n’est pas conservé.
list-delete = Supprimer cette liste…
list-delete-warning = Supprimer la liste supprime aussi ses éléments, les statuts, favoris et notes de chacun. C'est définitif.
list-delete-confirm = Supprimer la liste
permission-viewer = Lecteur
permission-editor = Éditeur
permission-owner = Propriétaire
member-you = vous
member-permission = Droit
member-add = Ajouter le membre
member-add-hint = Les lecteurs lisent et ont leur propre file ; les éditeurs ajoutent, modifient et suppriment aussi des éléments ; les propriétaires gèrent aussi les membres et la liste.
member-remove = Retirer
member-leave = Quitter
add-forbidden = Il faut être éditeur pour ajouter des éléments ici.
alert-dismiss = Fermer
alert-added-to-list = { $actor } vous a ajouté à { $list }.
alert-added = Ajouté à { $list } : { $title }
alert-already-in-list = Déjà dans { $list }.
alert-moved = Déplacé vers { $list }.
alert-not-moved = Non déplacé : { $list } contient déjà ce lien.
error-no-such-user = Aucun utilisateur n'a cette adresse e-mail.
error-already-member = Cet utilisateur est déjà membre.
error-not-member = Cet utilisateur n'est pas membre de cette liste.
error-last-owner = Une liste garde au moins un propriétaire : nommez d'abord quelqu'un d'autre.
error-list-name = Les noms de liste font de 1 à 100 caractères.
error-list-description = Les descriptions font au plus 5000 caractères.
error-ttl = Les durées de vie sont un nombre de jours de 1 à 3650, ou vides pour la valeur par défaut.
error-focus-text = Dites ce qu’il faut chercher, en 1 à 500 caractères.
error-focus-day = Donnez le dernier jour au format AAAA-MM-JJ, entre aujourd’hui et dans un an.
error-list-icon = L'icône d'une liste est l'un des noms donnés dans la documentation de l'API, ou rien.
error-list = Liste introuvable.
error-move-forbidden = Vous ne pouvez pas ajouter d'éléments à cette liste.
error-move-conflict = Cette liste contient déjà cette URL.
nav-favourites = Favoris
nav-archive = Archives
favourites-title = Favoris
archive-title = Archives
sort-archived = Date d’archivage
sort-expires = Expiration la plus proche
search-unknown = Filtres inconnus, ignorés :
search-help-title = Filtres de recherche
search-help-words = Les mots cherchent dans le titre, l’URL, la source ou les étiquettes ; tous doivent correspondre. Les guillemets gardent une expression.
search-help-not = Un - devant un mot ou un filtre exclut ce qu’il trouve.
search-help-status = Mon statut
search-help-fav = Mes favoris
search-help-note = Porte une note de moi
search-help-why = Dit pourquoi le lire
search-help-new = Ajouté par d’autres depuis ma visite précédente
search-help-reason = Pourquoi il a quitté ma file
search-help-importance = Importance
search-help-type = Type (paper : publication, post : billet, rss : entrée de flux, other : autre)
search-help-tag = Étiquette
search-help-tagged = Porte au moins une étiquette
search-help-in-title = Le titre contient
search-help-url = L’URL contient
search-help-source = La source contient
search-help-by = Le nom affiché de qui l’a ajouté contient
search-help-age = Ajouté il y a moins de 7 jours, il y a plus de 2 semaines (h : heures, d : jours, w : semaines)
search-help-expires = Non lu, et quitte ma file dans moins de 7 jours, dans plus de 2 semaines (h : heures, d : jours, w : semaines)
search-help-length = Prend moins de 20 minutes, ou plus de 20 minutes
search-help-fits = De quoi lire en 20 minutes : les éléments les mieux classés qui tiennent ensemble, parmi ce que trouve le reste de la recherche
error-search = Filtres inconnus :
nav-unread = Non lus
nav-tags = Étiquettes
nav-lists-manage = Gérer les listes
nav-menu = Menu
nav-account = Compte
tags-title = Étiquettes
tags-empty = Aucune étiquette pour l’instant. Étiquetez un élément en l’ajoutant ou en le modifiant, et retrouvez-le ici.
tags-hint = Le nombre indique combien d’éléments portent l’étiquette, archives comprises.
tags-filter = Trouver une étiquette
tags-top = Les plus utilisées
tags-all = Toutes les étiquettes
tags-no-match = Aucune étiquette ne correspond.
tags-items = { $n ->
    [one] { $n } élément
   *[other] { $n } éléments
}
pick-title = Choisis pour moi
random = Surprends-moi
random-title = Un non-lu au hasard
one-title = Un par un
one-leave = Retour à la file
one-left = { $n ->
    [one] 1 restant
   *[other] { $n } restants
}
one-archived = Archivé : { $title }
one-kept = Toujours non lu : { $title }
one-back = Y revenir
one-skip = Passer
one-end = C’était le dernier.
search-options = Filtres
nav-admin = Administration
admin-title = Administration
admin-users = Utilisateurs
admin-settings = Général
role-admin = Admin
role-user = Utilisateur
field-role = Rôle
login-method-password = Mot de passe
login-method-oidc = SSO
login-method-both = Mot de passe et SSO
login-method-none = Jetons d'API seulement
user-disabled = Désactivé
user-never-active = jamais actif
user-lists = { $n ->
    [one] { $n } liste
   *[other] { $n } listes
}
user-items = { $n ->
    [one] { $n } élément ajouté
   *[other] { $n } éléments ajoutés
}
user-create-title = Nouvel utilisateur
user-create = Créer l'utilisateur
user-password-optional = Mot de passe (facultatif)
user-create-hint = Sans mot de passe, l'utilisateur ne peut pas se connecter avec : cela convient à un agent, qui utilise des jetons d'API.
user-login-method = Se connecte avec
user-created = Créé
user-last-active = Dernière activité
user-role-from-groups = Les groupes de cet utilisateur redéfinissent son rôle à chaque connexion par SSO.
user-sessions = { $n ->
    [one] { $n } session active.
   *[other] { $n } sessions actives.
}
user-logout = Déconnecter partout
user-logout-hint = Ses jetons d'API restent valables.
user-disable = Désactiver
user-disable-hint = Ferme ses sessions et arrête ses jetons d'API immédiatement. Ses listes, éléments et statuts sont conservés, et vous pourrez le réactiver.
user-enable = Réactiver
user-enable-hint = Il pourra se reconnecter, et ses jetons d'API fonctionneront à nouveau.
user-delete = Supprimer cet utilisateur…
user-delete-warning = Cela supprime ses statuts, favoris, notes, sessions et jetons d'API. Les éléments qu'il a ajoutés aux listes partagées restent, attribués à un utilisateur supprimé. C'est définitif ; pour pouvoir revenir en arrière, désactivez-le plutôt.
user-delete-lists = { $n ->
    [one] { $n } liste dont personne d'autre n'est membre sera supprimée avec ses éléments.
   *[other] { $n } listes dont personne d'autre n'est membre seront supprimées avec leurs éléments.
}
user-delete-handover = { $n ->
    [one] { $n } liste partagée dont il est le seul propriétaire passera à un autre membre.
   *[other] { $n } listes partagées dont il est le seul propriétaire passeront chacune à un autre membre.
}
user-delete-confirm = Supprimer l'utilisateur
user-deleted = un utilisateur supprimé
instance-name = Nom de l'instance
instance-signup = Inscription ouverte
instance-signup-no-local = Sans effet ici : la connexion par mot de passe est désactivée dans la configuration.
instance-ttl-hint = Combien de temps un élément non lu reste avant d'expirer, selon l'importance, pour les listes qui n'ont pas leurs propres durées. Un changement s'applique aux éléments ajoutés ensuite.
instance-snooze = Report
instance-snooze-hint = Combien de temps un élément repoussé reste avant d'expirer. Vide : une nouvelle durée de vie complète, selon l'importance.
instance-session = Rester connecté pendant
instance-session-hint = Vide : la valeur de la configuration du serveur. Un changement s'applique aux connexions suivantes.
signup-title = Créer un compte
alert-now-owner = Vous êtes maintenant propriétaire de { $list } : le compte de son propriétaire précédent a été supprimé.
error-email-taken = Un autre compte a déjà cette adresse e-mail.
error-last-admin = C'est le seul administrateur actif : nommez d'abord un autre administrateur.
error-instance-name = Les noms d'instance font de 1 à 50 caractères.
error-default-ttl = Les durées de vie sont un nombre de jours de 1 à 3650.
error-duration = Les durées sont un nombre de jours de 1 à 3650, ou vides pour la valeur par défaut.
settings-security = Sécurité
settings-connections = Applications
settings-saved = Enregistré.
break-title = Pause de lecture
break-hint = Vos éléments vous attendent pendant votre absence, au lieu d’expirer. Le temps de ceux ajoutés entre-temps commence à votre retour. Rien ne change pour les autres.
break-back-on = De retour le
break-start = Commencer la pause
break-change = Modifier
break-end = Terminer la pause
break-on = En pause jusqu’au { $date }
error-break-date = Donnez le jour de votre retour au format AAAA-MM-JJ, entre demain et dans un an.
settings-export = Export
export-hint = Vos listes et celles partagées avec vous, avec tous leurs éléments et vos propres statuts, favoris et notes, dans un seul fichier JSON. Un autre délire peut l’importer.
export-download = Télécharger mes données
import-title = Import
import-hint = Un export de délire rétablit ses listes, éléments et flux, avec vos statuts, favoris et notes. Un fichier de favoris ajoute ses liens à une liste. Un lien déjà dans la liste reste tel quel.
import-open = Importer un fichier
import-source = Source
import-bookmarks = Favoris
import-delire-hint = L’export rétablit ses propres listes, éléments et flux, avec vos statuts, favoris et notes.
import-no-list = Les favoris vont dans une liste, et vous n’en avez aucune où ajouter.
import-file = Fichier
import-file-hint = Jusqu’à 20 Mo. Un lien déjà dans la liste reste tel quel.
import-submit = Importer
import-busy = Import en cours…
import-done = Import terminé
import-created = nouvelle liste
import-nothing = Ce fichier ne contient aucune liste.
import-read-only = rien d’importé : vous ne pouvez que lire cette liste
import-added = { $n ->
    [one] { $n } ajouté
   *[other] { $n } ajoutés
}
import-known = { $n } déjà là
import-sources = { $n ->
    [one] { $n } flux ajouté
   *[other] { $n } flux ajoutés
}
import-invalid = { $n ->
    [one] { $n } n’a pas pu être importé
   *[other] { $n } n’ont pas pu être importés
}
error-import-file = Ce fichier n’est ni un export de délire, ni un fichier de favoris.
error-import-is-bookmarks = C’est un fichier de favoris. Choisissez Favoris comme source.
error-import-is-delire = C’est un export de délire. Choisissez délire comme source.
error-import-newer = Ce fichier vient de délire { $version }, plus récent. Mettez d’abord cette instance à jour.
error-import-large = Ce fichier dépasse 20 Mo.
error-import-list = Choisissez la liste où vont les favoris.
session-device = { $browser } sur { $system }
token-new = Nouveau jeton
token-revoke-title = Révoquer { $name } ?
token-revoke-warning = Tout ce qui utilise ce jeton cesse de fonctionner immédiatement. C'est définitif.
cancel = Annuler
ok = OK
instance-expiry = Expiration
instance-sessions = Sessions
instance-signup-hint = Tout le monde peut créer un compte depuis la page de connexion.
days = jours
time-now = à l'instant
time-ago = il y a { $span }
time-in = dans { $span }
span-minutes = { $n ->
    [one] { $n } minute
   *[other] { $n } minutes
}
span-hours = { $n ->
    [one] { $n } heure
   *[other] { $n } heures
}
span-days = { $n ->
    [one] { $n } jour
   *[other] { $n } jours
}
span-months = { $n ->
    [one] { $n } mois
   *[other] { $n } mois
}
span-years = { $n ->
    [one] { $n } an
   *[other] { $n } ans
}
list-new = Nouvelle liste
list-description-hint = À quoi sert la liste, et des consignes pour ceux qui l'alimentent, comme les endroits où chercher.
list-description-whole = Description complète
list-members = { $n } membres
member-remove-title = Retirer { $name } ?
member-remove-warning = Cette personne perd l'accès à la liste. Ses statuts, favoris et notes y sont supprimés définitivement.
member-leave-title = Quitter { $list } ?
member-leave-warning = Vous perdez l'accès à la liste. Vos statuts, favoris et notes y sont supprimés définitivement. Pour revenir, il faudra qu'un propriétaire vous ajoute à nouveau.
shortcuts-title = Raccourcis clavier
shortcuts-move = Élément suivant ou précédent
shortcuts-open = Ouvrir l’élément ; sur sa page, l’original
shortcuts-done = Lu, Pas pour moi, Annuler ou Désarchiver, selon ce que l’élément propose
shortcuts-snooze = Repousser, quand c’est proposé
shortcuts-favourite = Ajouter à mes favoris, ou retirer
shortcuts-search = Rechercher
shortcuts-help = Ces raccourcis
icon-none = Aucune
icon-book-open = Livre
icon-newspaper = Journal
icon-graduation-cap = Chapeau de diplômé
icon-languages = Langues
icon-lightbulb = Ampoule
icon-brain = Cerveau
icon-flask-conical = Fiole
icon-rocket = Fusée
icon-bot = Robot
icon-cpu = Puce
icon-code = Code
icon-terminal = Terminal
icon-database = Base de données
icon-shield = Bouclier
icon-globe = Globe
icon-rss = Flux
icon-video = Vidéo
icon-headphones = Casque audio
icon-eighth-notes = Notes de musique
icon-camera = Appareil photo
icon-palette = Palette de peintre
icon-gamepad-2 = Manette de jeu
icon-chef-hat = Toque de chef
icon-plane = Avion
icon-car = Voiture
icon-mountain = Montagne
icon-dumbbell = Haltère
icon-stethoscope = Stéthoscope
icon-leaf = Feuille
icon-paw-print = Empreinte de patte
icon-house = Maison
icon-wrench = Clé à molette
icon-users = Personnes
icon-heart = Cœur
icon-star = Étoile
icon-briefcase = Mallette
icon-chart-line = Courbe
icon-coins = Pièces de monnaie
icon-landmark = Bâtiment à colonnes
icon-scale = Balance
icon-map = Carte
icon-calendar = Calendrier
icon-clapperboard = Clap de cinéma
icon-telescope = Télescope
icon-puzzle = Pièce de puzzle
icon-shopping-cart = Chariot
icon-coffee = Tasse de café
icon-baby = Bébé
icon-cloud-sun = Soleil et nuage
icon-pen-tool = Plume

feed-title = Suivre cette liste dans un lecteur de flux
feed-hint = Votre adresse pour les éléments les plus récents de la liste. Quiconque l'a peut les lire sans se connecter : gardez-la pour vous. Aucune note n'y figure, et lire là-bas n'archive rien ici.
feed-address = Votre adresse de flux
feed-created-at = Créée
feed-create = Créer une adresse
feed-created = Votre adresse de flux. Copiez-la maintenant : elle ne sera plus affichée.
feed-replace = Remplacer
feed-replace-title = Remplacer cette adresse ?
feed-replace-warning = L'adresse actuelle cesse de fonctionner immédiatement. Vous en recevez une nouvelle à donner à votre lecteur de flux.
feed-remove = Supprimer
feed-remove-title = Supprimer cette adresse ?
feed-remove-warning = Elle cesse de fonctionner immédiatement, et les lecteurs de flux qui l'utilisent ne reçoivent plus cette liste.

sources-title = Sources
sources-failing = Une source a un problème
sources-hint = Des flux que délire lit pour vous toutes les heures : leurs nouvelles entrées deviennent des éléments de la liste. Seuls ses propriétaires voient ceci.
source-add = Ajouter une source
source-url = Adresse du flux, ou de son site
source-url-hint = Les 5 entrées les plus récentes sont ajoutées d'abord, les plus anciennes jamais. Ensuite, 20 par heure au plus.
source-busy = Lecture du flux…
source-checked = Vérifiée
source-waiting = { $n ->
    [one] 1 entrée sur le point d'être ajoutée
   *[other] { $n } entrées sur le point d'être ajoutées
}
source-last = { $n ->
    [one] Dernier élément sorti de la file
   *[other] { $n } derniers éléments sortis de la file
}
source-read = { $n ->
    [one] { $n } lu
   *[other] { $n } lus
}
source-not-interesting = { $n } pas pour moi
source-expired = { $n ->
    [one] { $n } expiré
   *[other] { $n } expirés
}
source-favourite = { $n ->
    [one] { $n } favori
   *[other] { $n } favoris
}
source-ignored = Personne n’a lu un seul de ces éléments.
source-change = Modifier
source-change-hint = Pour les prochaines entrées. Les éléments déjà dans la liste ne changent pas.
source-remove = Retirer
source-remove-title = Retirer { $name } ?
source-remove-warning = délire ne lit plus ce flux. Les éléments qu'il a apportés restent dans la liste.
source-unreachable = Impossible de joindre cette adresse.
source-http = Le site a répondu par une erreur.
source-too-large = Ce flux est trop volumineux : plus de 1 Mo.
source-not-a-feed = Aucun flux trouvé à cette adresse.
error-source-known = Ce flux est déjà une source de cette liste.
error-source-many = Une liste a 100 sources au plus.
error-source-gone = Vous ne pouvez plus ajouter de sources à cette liste.
nav-guide = Guide
guide-back = Retour
guide-next = Suivant
guide-skip = Passer
guide-place = Écran { $n } sur { $total }
guide-expiry-title = Votre file se vide toute seule
guide-expiry-text = Les liens non lus ne s’empilent pas. Leur importance décide du temps qu’ils restent ; ensuite, ils rejoignent vos Archives, sans jamais être supprimés.
guide-stays = reste
guide-then = Ensuite : Archives
guide-kept = gardé, pas supprimé
guide-add-title = Ajoutez des liens de partout
guide-add-text = Avec Ajouter, collez une adresse. Sur ordinateur, utilisez le bookmarklet des Réglages, onglet Applications. Sur un téléphone Android, installez délire comme application, puis partagez-lui des pages.
guide-computer = ordinateur
guide-share = Partager, puis délire
guide-feedback-title = Dites ce qui valait le coup
guide-feedback-text = Lu, Pas pour moi ou ★. Les autres membres d’une liste le voient : qui ajoute des liens apprend ainsi ce qui plaît.
guide-example-link = Pourquoi les chats dorment autant
guide-lists-title = Une liste par sujet
guide-lists-text = Vous commencez avec une liste, { default-list-name }. Créez-en autant que vous voulez, chacune avec son icône et ses délais d’expiration.
guide-example-science = Sciences
guide-example-recipes = Recettes
guide-sharing-title = Lisez à plusieurs
guide-sharing-text = Ajoutez des personnes à une liste, comme lecteurs, éditeurs ou propriétaires. Chacun a sa propre file : un lien que vous archivez reste dans la leur.
guide-you = Vous
guide-feeds-title = Des flux qui entrent, des flux qui sortent
guide-feeds-text = Une liste peut lire des flux RSS pour vous, et vous pouvez suivre chaque liste depuis votre lecteur de flux.
guide-feeds-in = Blogs, presse
guide-feeds-list = Votre liste
guide-feeds-out = Lecteur de flux

stats-title = Statistiques
stats-mine = Mes statistiques
stats-mine-text = Vous seulement : ce qui est arrivé dans votre file, et ce que vous en avez fait. Pour tous les membres d’une liste ensemble, ouvrez la page de la liste.
stats-period = Période
stats-last-month = Dernier mois
stats-last-quarter = Dernier trimestre
stats-last-year = Dernière année
stats-days = Du { $from } au { $to }
stats-choose = Choisir les jours
stats-i-read = J’ai lu
stats-how = Comment les éléments comptent
stats-hint-bars = La première barre est ce qui est arrivé, la seconde ce qui a quitté votre file. Ce que vous avez lu a pu arriver avant cette période.
stats-from = Du
stats-to = Au
stats-show = Afficher
stats-in = Arrivés
stats-hours = { $n }{ "\u00A0" }h
stats-far-more = Au moins 3 fois plus d’arrivées que de lectures
stats-empty = Rien n’est arrivé dans votre file ni ne l’a quittée pendant cette période.
stats-unknown = Les heures ne comptent pas les éléments sans durée : { $in } parmi les arrivés, { $read } parmi les lus.
stats-hint-now = Les éléments comptent selon leur statut actuel : un élément remis dans votre file n’est plus ni lu ni expiré.
stats-hint-links = Un lien présent dans plusieurs listes compte dans chacune, mais une seule fois dans toutes les listes.
stats-hint-favourites = Les étoiles n’ont pas de date : les favoris sont parmi les éléments comptés ici.
list-stats-hint = Depuis le { $since }, pour tous les membres ensemble. Chaque élément compte une fois : lu si quelqu’un l’a lu, sinon pas pour moi si quelqu’un l’a dit, sinon expiré une fois qu’il l’est pour tous. Les favoris sont parmi ces éléments et ceux ajoutés depuis.
error-period = Donnez les jours au format AAAA-MM-JJ, le premier avant le dernier ou le même.
error-since = Date since invalide.
paper-title = Détails de la publication
paper-venue = Parue dans : { $venue }
paper-archive = Sur { $venue }, une archive. Elle est peut-être aussi parue ailleurs.
paper-no-venue = OpenAlex ne dit pas où elle est parue.
paper-retracted = Rétractée : cette publication a été retirée après sa parution, selon OpenAlex.
paper-no-id = Recherche impossible : son adresse ne contient ni identifiant arXiv ni DOI.
paper-never = Pas encore recherchée.
paper-waiting = Recherche en cours sur OpenAlex. Rechargez la page dans un instant.
paper-not-found = Introuvable : OpenAlex n'a pas de publication avec le DOI { $doi }.
paper-failed = La recherche a échoué : OpenAlex n'a pas répondu comme prévu.
paper-copy = Copier le BibTeX
paper-copied = Copié.
paper-not-copied = Non copié. Ouvrez BibTeX et sélectionnez le texte.
instance-papers = Publications
instance-openalex-key = Clé d'API OpenAlex
instance-openalex-hint = délire interroge OpenAlex sur chaque publication ajoutée : ses auteurs, son résumé, où elle est parue, si elle a été rétractée, son BibTeX. Cela marche sans clé ; une clé gratuite relève les limites.
instance-openalex-set = Une clé est enregistrée. Saisissez-en une autre pour la remplacer.
instance-openalex-test = Tester la clé
openalex-key-works = La clé fonctionne.
openalex-key-refused = OpenAlex refuse cette clé.
openalex-key-untested = La clé n'a pas pu être testée : OpenAlex n'a pas répondu comme prévu.
openalex-key-removed = Clé supprimée.
instance-openalex-remove = Supprimer la clé
error-openalex-key = Une clé OpenAlex fait jusqu'à 200 caractères, sans espace.

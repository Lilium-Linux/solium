-- A dock whose icons are their windows. Copy the folder's files to
-- ~/.config/solium.

sol.surface("dock", {
    scene = "Dock.qml", layer = "top", interactive = true, reserve = { bottom = 80 },
    properties = { pinned = { "org.mozilla.firefox", "foot", "kitty", "org.gnome.Nautilus" } },
})

-- The windows' own ways of leaving and arriving are not needed: the icon is
-- the window.
return {}

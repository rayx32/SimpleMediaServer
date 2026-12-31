PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY,val TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS roots(
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 volume TEXT NOT NULL DEFAULT '', path TEXT NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL,
 UNIQUE(volume,path)
);
CREATE TABLE IF NOT EXISTS media(
 id INTEGER PRIMARY KEY AUTOINCREMENT, root INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
 relative TEXT NOT NULL, title TEXT NOT NULL, year TEXT NOT NULL, stamp TEXT NOT NULL,
 width INTEGER DEFAULT 0,height INTEGER DEFAULT 0,codec TEXT DEFAULT '',duration REAL DEFAULT 0,
 watched INTEGER DEFAULT 0,pos REAL DEFAULT 0,session TEXT DEFAULT '',
 overview TEXT DEFAULT '', tmdb INTEGER DEFAULT 0, next_lookup INTEGER DEFAULT 0,
 poster TEXT DEFAULT '',backdrop TEXT DEFAULT '',art_rev INTEGER DEFAULT 0,
 online INTEGER DEFAULT 1,added INTEGER DEFAULT (unixepoch()),changed INTEGER DEFAULT 0,
 UNIQUE(root,relative)
);
CREATE TABLE IF NOT EXISTS tracks(
 media INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, stamp TEXT, file INTEGER,
 name TEXT,PRIMARY KEY(media,stamp,file)
);

-- Keep playback history and original metadata on the media row. Pending
-- extras have no movie until all the files in the folder have been scanned.
CREATE TABLE IF NOT EXISTS movie_extras(
 media INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
 movie INTEGER REFERENCES media(id) ON DELETE CASCADE,
 title TEXT NOT NULL, category TEXT NOT NULL,
 checked_tmdb INTEGER NOT NULL DEFAULT 0, tmdb_category TEXT, next_lookup INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS extras_by_movie ON movie_extras(movie);

-- TV identity and provider metadata are independent of file stamps and progress.
CREATE TABLE IF NOT EXISTS tv_shows(
 key TEXT PRIMARY KEY, title TEXT NOT NULL, year TEXT NOT NULL, guide TEXT,
 next_lookup INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS tv_episodes(
 media INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
 series TEXT NOT NULL REFERENCES tv_shows(key), season INTEGER NOT NULL,
 number INTEGER NOT NULL, through INTEGER NOT NULL DEFAULT 0,
 title TEXT NOT NULL, summary TEXT DEFAULT '', still TEXT DEFAULT '', cover TEXT DEFAULT '',
 verified INTEGER DEFAULT 0, manual INTEGER DEFAULT 0
);
CREATE INDEX IF NOT EXISTS tv_by_series ON tv_episodes(series,season,number);

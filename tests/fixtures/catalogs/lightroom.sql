-- A minimal Lightroom Classic catalog using the on-disk table and field names.
CREATE TABLE Adobe_images (
    id_local INTEGER PRIMARY KEY, id_global TEXT, masterImage INTEGER, copyName TEXT,
    rating, pick INTEGER, colorLabels TEXT, captureTime, fileWidth, fileHeight, rootFile INTEGER
);
CREATE TABLE AgLibraryRootFolder (
    id_local INTEGER PRIMARY KEY, absolutePath TEXT, relativePathFromCatalog TEXT
);
CREATE TABLE AgLibraryFolder (id_local INTEGER PRIMARY KEY, rootFolder INTEGER, pathFromRoot TEXT);
CREATE TABLE AgLibraryFile (id_local INTEGER PRIMARY KEY, folder INTEGER, baseName TEXT, extension TEXT);
CREATE TABLE Adobe_imageDevelopSettings (id_local INTEGER PRIMARY KEY, image INTEGER, text);
CREATE TABLE AgLibraryCollection (id_local INTEGER PRIMARY KEY, name TEXT, parent INTEGER, creationId TEXT, systemOnly TEXT);
CREATE TABLE AgLibraryCollectionImage (collection INTEGER, image INTEGER);
CREATE TABLE AgLibraryKeyword (id_local INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE AgLibraryKeywordImage (image INTEGER, tag INTEGER);
CREATE TABLE AgLibraryIPTC (image INTEGER, title TEXT, caption TEXT);

INSERT INTO AgLibraryRootFolder VALUES (1, '/formerly/originals', 'Originals');
INSERT INTO AgLibraryFolder VALUES (2, 1, 'Shoot/'), (3, 1, 'Empty/');
INSERT INTO AgLibraryFile VALUES (5, 2, 'beach', 'png'), (6, 2, 'missing', 'jpg'), (7, 2, 'movie', 'mov');
INSERT INTO Adobe_images VALUES
    (10, 'fixture-copy', 20, 'High Contrast', 3.0, -1, 'Review', '2025-04-02T15:26:40.125', 48, 32, 5),
    (20, 'fixture-master', NULL, NULL, 5, 1, 'Red', '2025-04-02T15:26:40.125', 48, 32, 5),
    (30, 'fixture-missing', 0, NULL, NULL, 0, '', NULL, 48, 32, 6),
    (31, 'fixture-video', NULL, NULL, 0, 0, '', NULL, 48, 32, 7);
INSERT INTO Adobe_imageDevelopSettings VALUES
    (100, 20, 's = { Exposure2012 = 0.75, Contrast2012 = 12, HasCrop = true,
                     CropLeft = 0.1, CropTop = 0.2, CropRight = 0.9, CropBottom = 0.8,
                     CropAngle = 0, ToneCurvePV2012 = {0, 0, 128, 152, 255, 255},
                     MaskGroupBasedCorrections = {{ What = "object { with } braces" }}, }'),
    (101, 10, 's = { Exposure2012 = -1.25, Contrast2012 = 40, ConvertToGrayscale = true }'),
    (102, 30, 's = os.execute("invalid")');
INSERT INTO AgLibraryCollection VALUES
    (10, 'Trips', NULL, 'com.adobe.ag.library.group', ''),
    (11, 'Beach selects', 10, 'com.adobe.ag.library.collection', ''),
    (12, 'Virtual edits', 10, 'com.adobe.ag.library.collection', ''),
    (13, 'Five stars', NULL, 'com.adobe.ag.library.smart_collection', '');
INSERT INTO AgLibraryCollectionImage VALUES (11, 20), (11, 30), (11, 31), (12, 10);
INSERT INTO AgLibraryKeyword VALUES (1, 'coast'), (2, 'monochrome');
INSERT INTO AgLibraryKeywordImage VALUES (20, 1), (20, 1), (10, 2);
INSERT INTO AgLibraryIPTC VALUES (20, 'By the water', 'North shore at dusk');

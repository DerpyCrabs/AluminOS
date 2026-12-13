#define COBJMACROS
#define _WIN32_WINNT 0x0a00
#include "common.h"
#include <initguid.h>
#include <dwrite_3.h>

static HRESULT STDMETHODCALLTYPE get_run(IDWriteTextAnalysisSource *self, UINT32 pos,
                                         const WCHAR **run, UINT32 *len)
{
    static const WCHAR chars[] = { 'A', 0x416, 0xdbff, 0xdfff, 'a' };
    (void)self;
    if (pos >= 5) return E_INVALIDARG;
    *run = chars + pos;
    *len = 5 - pos;
    return S_OK;
}

static void test_fallback(IDWriteFactory2 *f2)
{
    static IDWriteTextAnalysisSourceVtbl methods = { .GetTextAtPosition = get_run };
    IDWriteTextAnalysisSource source = { &methods };
    IDWriteFontFallback *fallback = NULL;
    IDWriteNumberSubstitution *subst = NULL;
    IDWriteFont *font = NULL;
    FLOAT scale;
    UINT32 length;
    if (FAILED(IDWriteFactory2_CreateNumberSubstitution(f2, DWRITE_NUMBER_SUBSTITUTION_METHOD_NONE,
            L"en-us", TRUE, &subst)) || !subst ||
        FAILED(IDWriteFactory2_GetSystemFontFallback(f2, &fallback)) || !fallback ||
        FAILED(IDWriteFontFallback_MapCharacters(fallback, &source, 0, 5, NULL, L"Arial",
            DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL,
            &length, &font, &scale)) || !font || length != 2 || scale != 1.0f)
        fail("system fallback", 7);
    IDWriteFont_Release(font);
    if (FAILED(IDWriteFontFallback_MapCharacters(fallback, &source, 2, 3, NULL, NULL,
            DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL,
            &length, &font, &scale)) || font || length != 2)
        fail("fallback UTF-16", 8);
    IDWriteNumberSubstitution_Release(subst);
    IDWriteFontFallback_Release(fallback);
    write_str("WIN64 font_fallback PASS\n");
}

static IDWriteFactory *factory;
static IDWriteFontFileLoader *source_loader;
static const void *font_key;
static UINT32 key_size, position, bindings, streams;

static ULONG STDMETHODCALLTYPE retain_collection(IDWriteFontCollectionLoader *self)
{
    (void)self;
    return ++bindings;
}
static ULONG STDMETHODCALLTYPE release_collection(IDWriteFontCollectionLoader *self)
{
    (void)self;
    return --bindings;
}
static ULONG STDMETHODCALLTYPE enum_release(IDWriteFontFileEnumerator *self)
{
    (void)self;
    return 0;
}
static HRESULT STDMETHODCALLTYPE next_file(IDWriteFontFileEnumerator *self, BOOL *found)
{
    (void)self;
    *found = position++ == 0;
    return S_OK;
}
static HRESULT STDMETHODCALLTYPE current_file(IDWriteFontFileEnumerator *self, IDWriteFontFile **out)
{
    (void)self;
    ++streams;
    return IDWriteFactory_CreateCustomFontFileReference(factory, font_key, key_size, source_loader, out);
}
static HRESULT STDMETHODCALLTYPE enumerate(IDWriteFontCollectionLoader *self, IDWriteFactory *f,
        const void *key, UINT32 len, IDWriteFontFileEnumerator **out)
{
    (void)self;
    static IDWriteFontFileEnumeratorVtbl methods = {
        .Release = enum_release, .MoveNext = next_file, .GetCurrentFontFile = current_file
    };
    static IDWriteFontFileEnumerator files = { &methods };
    if (f != factory || len != 4 || *(const UINT32 *)key != 42) return E_INVALIDARG;
    position = 0;
    *out = &files;
    return S_OK;
}

static void test_custom(IDWriteFactory *base, IDWriteFontFile *file, IDWriteFontFileLoader *loader)
{
    static IDWriteFontCollectionLoaderVtbl methods = {
        .AddRef = retain_collection, .Release = release_collection, .CreateEnumeratorFromKey = enumerate
    };
    static IDWriteFontCollectionLoader proxy = { &methods };
    IDWriteFontCollection *subset = NULL;
    UINT32 key = 42, index;
    BOOL exists;
    source_loader = loader;
    factory = base;
    if (FAILED(IDWriteFontFile_GetReferenceKey(file, &font_key, &key_size)) || !font_key ||
        SUCCEEDED(IDWriteFactory_CreateCustomFontCollection(base, &proxy, &key, sizeof key, &subset)) ||
        FAILED(IDWriteFactory_RegisterFontCollectionLoader(base, &proxy)) ||
        IDWriteFactory_RegisterFontCollectionLoader(base, &proxy) != DWRITE_E_ALREADYREGISTERED ||
        bindings != 1 || FAILED(IDWriteFactory_RegisterFontFileLoader(base, loader)))
        fail("loader registration", bindings);
    HRESULT hr = IDWriteFactory_CreateCustomFontCollection(base, &proxy, &key, sizeof key, &subset);
    if (FAILED(hr) || !subset || streams != 1 ||
        FAILED(IDWriteFontCollection_FindFamilyName(subset, L"Liberation Sans", &index, &exists)) ||
        !exists || index >= IDWriteFontCollection_GetFontFamilyCount(subset) ||
        FAILED(IDWriteFontCollection_FindFamilyName(subset, L"Liberation Serif", &index, &exists)) || exists)
        fail("custom collection", hr);
    IDWriteFontCollection_Release(subset);
    if (FAILED(IDWriteFactory_UnregisterFontFileLoader(base, loader)) ||
        FAILED(IDWriteFactory_UnregisterFontCollectionLoader(base, &proxy)) || bindings)
        fail("loader release", bindings);
    write_str("WIN64 custom_fonts PASS\n");
}

static void test_analysis(IDWriteFactory *base, IDWriteFactory2 *f2, IDWriteFontFace *face)
{
    UINT32 chars[] = { 'i', 'W' };
    UINT16 ids[2];
    DWRITE_GLYPH_METRICS metrics[2];
    if (FAILED(IDWriteFontFace_GetGlyphIndices(face, chars, 2, ids)) ||
        FAILED(IDWriteFontFace_GetDesignGlyphMetrics(face, ids, 2, metrics, FALSE)) ||
        metrics[0].advanceWidth >= metrics[1].advanceWidth)
        fail("glyph advances", 31);
    FLOAT advances[] = { 12.0f, 27.0f };
    DWRITE_GLYPH_OFFSET offsets[] = { {0, 0}, {2.0f, 3.0f} };
    DWRITE_GLYPH_RUN run = {face, 24.0f, 2, ids, advances, offsets, FALSE, 0};
    DWRITE_MATRIX matrix = {1, 0, 0, 1, 16, 8};
    for (unsigned gray = 0; gray < 2; ++gray) {
        IDWriteGlyphRunAnalysis *analysis = NULL;
        HRESULT hr = gray ? IDWriteFactory2_CreateGlyphRunAnalysis(f2, &run, &matrix,
            DWRITE_RENDERING_MODE_NATURAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_GRID_FIT_MODE_DISABLED,
            DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, 8, 24, &analysis)
            : IDWriteFactory_CreateGlyphRunAnalysis(base, &run, 1.0f, &matrix,
                DWRITE_RENDERING_MODE_NATURAL, DWRITE_MEASURING_MODE_NATURAL, 8, 24, &analysis);
        RECT r;
        DWRITE_TEXTURE_TYPE type = gray ? DWRITE_TEXTURE_ALIASED_1x1 : DWRITE_TEXTURE_CLEARTYPE_3x1;
        if (FAILED(hr) || !analysis ||
            FAILED(IDWriteGlyphRunAnalysis_GetAlphaTextureBounds(analysis, type, &r)) ||
            r.left < 24 || r.top >= 24 || r.right <= 48 || r.bottom > 34)
            fail("glyph bounds", 32);
        static BYTE buffer[32768], crop[32768];
        UINT stride = (r.right - r.left) * (gray ? 1 : 3);
        UINT bytes = stride * (r.bottom - r.top);
        if (!bytes || bytes > sizeof buffer ||
            SUCCEEDED(IDWriteGlyphRunAnalysis_CreateAlphaTexture(analysis, type, &r, buffer, bytes-1)) ||
            FAILED(IDWriteGlyphRunAnalysis_CreateAlphaTexture(analysis, type, &r, buffer, bytes)))
            fail("glyph mask", 33);
        r.top++;
        if (FAILED(IDWriteGlyphRunAnalysis_CreateAlphaTexture(analysis, type, &r, crop, bytes-stride)))
            fail("glyph crop", 34);
        BOOL ink = FALSE;
        for (UINT n = stride; n < bytes; ++n) {
            if (buffer[n] != crop[n-stride]) fail("glyph crop mismatch", 35);
            if (buffer[n] > 0 && buffer[n] < 255) ink = TRUE;
        }
        if (!ink || IDWriteGlyphRunAnalysis_Release(analysis)) fail("glyph alpha", 36);
    }
    write_str("WIN64 glyph_analysis PASS\n");
}

void mainCRTStartup(void)
{
    IDWriteFactory *base = NULL;
    IDWriteFactory2 *f2 = NULL;
    IDWriteFactory3 *f3 = NULL;
    IDWriteFontCollection *collection = NULL;
    IDWriteFontCollection1 *c1 = NULL;
    IDWriteFontSet *fonts = NULL, *found = NULL;
    IDWriteFontFaceReference *ref = NULL;
    IDWriteFontFace3 *face = NULL;
    if (FAILED(DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, &IID_IDWriteFactory,
                                  (IUnknown **)&base)) || !base ||
        FAILED(IDWriteFactory_QueryInterface(base, &IID_IDWriteFactory2, (void **)&f2)) ||
        FAILED(IDWriteFactory_QueryInterface(base, &IID_IDWriteFactory3, (void **)&f3)) ||
        !f2 || !f3 || FAILED(IDWriteFactory_GetSystemFontCollection(base, &collection, FALSE)) ||
        !collection || FAILED(IDWriteFontCollection_QueryInterface(collection,
                                &IID_IDWriteFontCollection1, (void **)&c1)) || !c1 ||
        FAILED(IDWriteFontCollection1_GetFontSet(c1, &fonts)) || !fonts ||
        IDWriteFontSet_GetFontCount(fonts) < 3)
        fail("system collection", 1);
    test_fallback(f2);
    DWRITE_FONT_PROPERTY prop = {DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME, L"LiberationSans", L""};
    if (FAILED(IDWriteFontSet_GetMatchingFonts(fonts, &prop, 1, &found)) ||
        !found || IDWriteFontSet_GetFontCount(found) != 1 ||
        FAILED(IDWriteFontSet_GetFontFaceReference(found, 0, &ref)) ||
        !ref || !IDWriteFontFaceReference_GetFileSize(ref) ||
        FAILED(IDWriteFontFaceReference_CreateFontFace(ref, &face)) || !face)
        fail("font reference", 2);
    test_analysis(base, f2, (IDWriteFontFace *)face);
    UINT32 cps[] = { 'A', 0x416, 0x10ffff };
    UINT16 glyphs[3];
    if (FAILED(IDWriteFontFace3_GetGlyphIndices(face, cps, 3, glyphs)) ||
        !glyphs[0] || !glyphs[1] || glyphs[1] == glyphs[0] || glyphs[2] ||
        !IDWriteFontFace3_HasCharacter(face, cps[1]) || IDWriteFontFace3_HasCharacter(face, cps[2]))
        fail("font coverage", 3);
    IDWriteFontFile *file;
    IDWriteFontFileLoader *loader;
    IDWriteLocalFontFileLoader *local;
    UINT32 count = 1;
    if (FAILED(IDWriteFontFace3_GetFiles(face, &count, &file)) || count != 1 ||
        FAILED(IDWriteFontFile_GetLoader(file, &loader)) ||
        FAILED(IDWriteFontFileLoader_QueryInterface(loader, &IID_IDWriteLocalFontFileLoader, (void **)&local)))
        fail("file loader", 4);
    test_custom(base, file, loader);
    IDWriteFontSet_Release(found);
    prop.propertyId = DWRITE_FONT_PROPERTY_ID_FULL_NAME;
    prop.propertyValue = L"Liberation Serif";
    if (FAILED(IDWriteFontSet_GetMatchingFonts(fonts, &prop, 1, &found)) ||
        IDWriteFontSet_GetFontCount(found) != 1) fail("full name", 5);
    IDWriteFontSet_Release(found);
    prop.propertyValue = L"not-an-installed-font";
    if (FAILED(IDWriteFontSet_GetMatchingFonts(fonts, &prop, 1, &found)) ||
        IDWriteFontSet_GetFontCount(found) != 0) fail("missing name", 6);
    IDWriteFontSet_Release(found);
    IDWriteLocalFontFileLoader_Release(local);
    IDWriteFontFileLoader_Release(loader);
    IDWriteFontFile_Release(file);
    IDWriteFontFace3_Release(face);
    IDWriteFontFaceReference_Release(ref);
    IDWriteFontSet_Release(fonts);
    IDWriteFontCollection1_Release(c1);
    IDWriteFontCollection_Release(collection);
    IDWriteFactory3_Release(f3);
    IDWriteFactory2_Release(f2);
    IDWriteFactory_Release(base);
    write_str("WIN64 dwrite_fonts PASS\n");
    ExitProcess(0);
}

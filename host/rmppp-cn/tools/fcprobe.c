/* fcprobe.c - log the font patterns xochitl asks fontconfig for.
 *
 * Development/diagnostic helper only: rmppp-cn never loads this.  It exists
 * so the measurement behind README's "why the boxes happen" section can
 * be reproduced on another firmware.
 *
 * Build for the tablet (aarch64) and run with:
 *   LD_PRELOAD=/home/root/fcprobe.so FCPROBE_LOG=/home/root/fcprobe.log xochitl
 *
 * It wraps FcFontMatch and FcFontSort, appends one line per call:
 *   [match] family="Noto Sans" | lang=zh | charset=1234
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct _FcPattern FcPattern;
typedef struct _FcConfig FcConfig;
typedef struct _FcCharSet FcCharSet;
typedef struct _FcFontSet FcFontSet;
typedef int FcResult;
typedef int FcBool;
typedef unsigned char FcChar8;

extern FcChar8 *FcPatternFormat(FcPattern *, const FcChar8 *);
extern void FcStrFree(FcChar8 *);
extern int FcPatternGetCharSet(FcPattern *, const char *, int, FcCharSet **);
extern int FcCharSetCount(const FcCharSet *);
extern FcPattern *FcFontMatch(FcConfig *, FcPattern *, FcResult *);
extern FcFontSet *FcFontSort(FcConfig *, FcPattern *, FcBool, FcCharSet **, FcResult *);

static FILE *log_file;

static void log_pattern(const char *tag, FcPattern *pattern)
{
    FcCharSet *charset = NULL;
    FcChar8 *text;
    int count = -1;

    if (!log_file) {
        const char *path = getenv("FCPROBE_LOG");
        log_file = fopen(path ? path : "/tmp/fcprobe.log", "a");
        if (!log_file)
            return;
    }

    text = FcPatternFormat(pattern, (const FcChar8 *)"%{family} | lang=%{lang}");
    if (FcPatternGetCharSet(pattern, "charset", 0, &charset) == 0 && charset)
        count = FcCharSetCount(charset);

    fprintf(log_file, "[%s] %s | charset=%d\n", tag,
            text ? (const char *)text : "?", count);
    fflush(log_file);
    if (text)
        FcStrFree(text);
}

FcPattern *FcFontMatch(FcConfig *config, FcPattern *pattern, FcResult *result)
{
    static FcPattern *(*real)(FcConfig *, FcPattern *, FcResult *);
    if (!real)
        real = dlsym(RTLD_NEXT, "FcFontMatch");
    log_pattern("match", pattern);
    return real(config, pattern, result);
}

FcFontSet *FcFontSort(FcConfig *config, FcPattern *pattern, FcBool trim,
                      FcCharSet **csp, FcResult *result)
{
    static FcFontSet *(*real)(FcConfig *, FcPattern *, FcBool, FcCharSet **, FcResult *);
    if (!real)
        real = dlsym(RTLD_NEXT, "FcFontSort");
    log_pattern("sort", pattern);
    return real(config, pattern, trim, csp, result);
}

#!/bin/bash

set -ex # Exit on error, print commands

cd "$(dirname "$0")/.."

# Dependencies, in MSYS2: gettext, sed and diffutils

# Extract the translation strings present in the Glade file

# Regenerate the base ".pot" (translation template) file

xgettext --c++ -kgettext -kpgettext --from-code utf-8 -o translations/track-ident.pot.new \
    track-ident/src/*.rs track-ident/src/core/audio_controllers/*.rs track-ident/src/core/*.rs \
    track-ident/src/core/fingerprinting/*.rs track-ident/src/gui/*.rs track-ident/src/gui/*/*.rs \
    track-ident/src/plugins/*.rs track-ident/src/utils/*.rs \

xgettext --join-existing --from-code=UTF-8 --add-comments \
    --keyword=_ --keyword=C_:1c,2 -o translations/track-ident.pot.new \
    track-ident/assets/blueprint/*.blp

xgettext --join-existing --its translations/track-ident.its -o translations/track-ident.pot.new \
    track-ident/assets/freedesktop/io.github.demiartx.track-ident.metainfo.xml

newPotDate=`grep "POT-Creation-Date:" translations/track-ident.pot.new | sed 's/.\{3\}$//'`
oldPotDate=`grep "POT-Creation-Date:" translations/track-ident.pot | sed 's/.\{3\}$//'`
sed -i.bak 's/'"${newPotDate}"'/'"${oldPotDate}"'/' "translations/track-ident.pot.new"
set +x
changes=`diff "translations/track-ident.pot" "translations/track-ident.pot.new" || true`
if [ ! -z "$changes" ]; then
    set -x
    sed -i.bak 's/'"${oldPotDate}"'/'"${newPotDate}"'/' "translations/track-ident.pot.new"
    mv "translations/track-ident.pot.new" "translations/track-ident.pot"
else
    set -x
    rm "translations/track-ident.pot.new"
fi
rm "translations/track-ident.pot.new.bak"

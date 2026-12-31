x=''
shopt -s dotglob
g='?'
cat < <(printf '%s\n' "$(printf '<%s>\n' L"${u-${x^a}}"R d/$(printf %s "$g").?xt)" d/$g d/$(printf %s "$g").txt)

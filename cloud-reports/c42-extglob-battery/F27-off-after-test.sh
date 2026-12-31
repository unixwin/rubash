shopt -u extglob
[[ oat == @(wheat|oat) ]]
printf 'test=%s\n' "$?"
shopt -q extglob
printf 'option=%s\n' "$?"
printf '%s' @(oat|rye)

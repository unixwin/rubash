# Distinguish leading zeros, arithmetic text and decimal keys
typeset -A zones=([04]=p [2+2]=q [4]=r)
echo "${zones[04]}:${zones[2+2]}:${zones[4]}:${#zones[@]}"

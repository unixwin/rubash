# Apply uppercase to indexed values written in different ways
typeset -au rack=(a 'b C')
rack[1]+=d
rack+=(ef)
printf '[%s]\n' "${rack[@]}"

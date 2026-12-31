shopt -s nocaseglob
shopt -s nullglob
n=3
printf '%s\n' Ld/a' '*.?xt:$# d/?$(((n != 0) % 2 + 1))* $(($(printf %s $((n * 2))) + 1)) > >(cat)

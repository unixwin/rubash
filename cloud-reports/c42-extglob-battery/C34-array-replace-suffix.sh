shopt -s extglob
v=(one.cc two.cxx three.h keep)
printf '%s\n' "${v[@]/%.@(cc|cxx|h)/.o}"

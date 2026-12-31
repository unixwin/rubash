shopt -u extglob
: >box >fox
p='@(box|fox)'
printf '[%s]\n' $p

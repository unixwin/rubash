PS1= HISTSIZE=2 HISTFILESIZE=50 HISTFILE=book ./shell --noprofile --norc -i <<'INPUT'
shopt -u histappend
: amber
: leaf
exit
INPUT
cat book

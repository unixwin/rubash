PS1= HISTFILE=book ./shell --noprofile --norc -i <<'INPUT'
shopt -u histappend
history -c
history -s amber
exit
INPUT
cat book

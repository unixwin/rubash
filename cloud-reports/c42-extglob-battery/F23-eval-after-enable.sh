shopt -u extglob
: >leaf >tree
shopt -s extglob; eval 'printf "%s\n" @(leaf|tree)'

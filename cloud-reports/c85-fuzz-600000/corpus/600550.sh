x=ab
{
  read -r v
  i=0
  while (( i < 2 )); do
    (( ++i ))
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    case "$x$1" in
      a*|b*)
        set -o pipefail
        {
          x+=z
          printf '<%s>\n' "58:$x:$1:$#" >&2
          :
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    trap - ERR
    if (( i == 2 )); then break; fi
    x+=a
  done
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out

x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
case "$x$1" in
  [ab]*)
    {
      read -r v
      for ((i=1;i<=3;i++)); do
        if (( i == 2 )); then continue; fi
        set -o pipefail
        {
          if (( $# == 0 )); then
            printf '%s ' "38:$x:$i:$j"
            (( n % 2 ))
          else
            echo "no:$x"
          fi
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        :
      done
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - DEBUG

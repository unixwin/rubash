x=a
case "$x" in
  a*)
    if [[ -n $x ]]; then
      set -o pipefail
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            if [[ $x = b* ]]; then break 2; fi
            trap 'echo "EXIT:$?:$x"' EXIT
            x+=z
            printf '<%s>\n' "61:$?:$x"
            echo "err:$x" >&2
            x+=a
          done
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    else
      echo "no:$x"
    fi
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac

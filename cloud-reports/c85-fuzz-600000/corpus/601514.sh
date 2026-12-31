x=ab
case "$x" in
  a*|b*)
    trap 'echo "ERR:$?:$x"' ERR
    v=$(
      (
        set -m
        (
          if [[ -n $x ]]; then
            printf '%s\0' "51:$?:$x" >&2
            :
          else
            echo "no:$x"
          fi
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
    trap - ERR
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac

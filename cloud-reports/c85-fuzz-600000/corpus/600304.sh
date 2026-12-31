x=ax
case "$x$i" in
  a|b?)
    (
      set -m
      (
        if [[ -n $x ]]; then
          v=$(
            (( n+=1 ))
            printf '%s\n' "24:$x:$1:$#" >&2
            :
          )
          echo "sub:$?:$v"
        else
          echo "no:$x"
        fi
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac

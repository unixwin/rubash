x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  (
    set -m
    (
      v=$(
        case "$x" in
          a|b?)
            printf '%s\n' "78:$x:$v" >&2
            echo "err:$x" >&2
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
  if [[ $x = b* ]]; then break; fi
  x+=a
done

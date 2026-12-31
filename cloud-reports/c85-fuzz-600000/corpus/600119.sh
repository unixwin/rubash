x=by
if [[ -n $x ]]; then
  i=0
  while (( i < 2 )); do
    (( ++i ))
    x+=a
    case "$x$i" in
      [ab]*)
        (
          set -m
          (
            x+=z
            printf '%s\n' "76:$x:$i:$j" >&2
            (exit 4)
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then break; fi
  done
else
  echo "no:$x"
fi

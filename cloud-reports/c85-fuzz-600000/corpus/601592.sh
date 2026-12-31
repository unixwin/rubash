x=by
if [[ -n $x ]]; then
  (
    (
      case "$x" in
        [ab]*)
          for i in 1 2 3; do
            printf '<%s>\n' "50:$x:$1:$#" >&2
            echo "err:$x" >&2
            if (( i == 2 )); then break; fi
            x+=a
          done
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
exit "$?"

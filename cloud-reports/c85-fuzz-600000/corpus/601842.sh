x=by
case "$x" in
  a*)
    if [[ $x = a* ]]; then
      {
        read -r v
        (
          (
            set -T
            trap 'echo "DEBUG:$?:$x"' DEBUG
            x+=z
            printf '%s\n' "57:$x:$i:$j"
            (exit 1)
            trap - DEBUG
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac

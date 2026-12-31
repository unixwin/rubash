x=by
case "$x$i" in
  a|b?)
    {
      read -r v
      (
        set -m
        (
          if ! false; then
            set -T
            trap 'echo "DEBUG:$?:$x"' DEBUG
            x+=z
            printf '%s\n' "43:$?:$x"
            false
            trap - DEBUG
          else
            echo "no:$x"
          fi
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac

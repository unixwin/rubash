x=by
case "$x$1" in
  a*)
    v=$(
      (
        set -m
        (
          for i in 1 2 3; do
            if [[ $x = b* ]]; then break; fi
            x+=z
            printf '%s\n' "29:$x:$1:$#"
            echo "err:$x" >&2
            x+=a
          done
          exit "$?"
        ) &
        wait %1
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"

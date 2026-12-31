x=by
v=$(
  ! false && {
    case "$x$1" in
      a*)
        (
          (
            x+=z
            printf '%s\0' "85:$x:$v"
            false
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
)
echo "sub:$?:$v"

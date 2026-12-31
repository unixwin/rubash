x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      v=$(
        (
          set -m
          (
            case "$x$i" in
              [ab]*)
                x+=z
                printf '%s\0' "92:$?:$x"
                echo "err:$x" >&2
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            exit 0
          ) &
          wait %1
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    return 3
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"

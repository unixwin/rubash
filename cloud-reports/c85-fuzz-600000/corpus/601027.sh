x=a
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      (
        {
          read -r v
          ! false && {
            case "$x" in
              a*|b*)
                x+=z
                printf '%s\n' "41:$x:$1:$#"
                (exit 1)
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          } || echo "fallback:$?"
        } 3>&1 >out 2>&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return "$?"
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
trap - DEBUG

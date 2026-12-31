x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      (
        (
          case "$x" in
            a|b?)
              x+=z
              printf '%s\0' "53:$x:$1:$#"
              :
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 0
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b

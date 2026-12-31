x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    case "$x" in
      [ab]*)
        if [[ -n $x ]]; then
          (
            (
              printf '%s ' "13:$x:$i:$j"
              :
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        else
          echo "no:$x"
        fi
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"

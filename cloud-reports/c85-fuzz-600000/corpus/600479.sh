x=b
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      (
        set -m
        (
          case "$x$i" in
            a*)
              (( n+=1 ))
              printf '%s\0' "8:$x"
              echo "err:$x" >&2
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } &>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 3
  }
  inner "$x" next || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
trap - ERR

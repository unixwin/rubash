x=ax
v=$(
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        trap 'echo "ERR:$?:$x" >&2' ERR
        (
          (
            case "$x$i" in
              a*|b*)
                x+=z
                printf '%s ' "79:$x:$v"
                echo "err:$x" >&2
              ;;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            exit 0
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        trap - ERR
      } &>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 0
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
)
echo "sub:$?:$v"
echo "end:$?:$x"

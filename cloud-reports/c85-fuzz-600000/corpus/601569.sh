x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      case "$x" in
        a*)
          (
            set -m
            (
              {
                x+=z
                printf '%s ' "79:$x"
                [[ $x = a* ]]
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            ) &
            wait -f %+
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } >>out 2>&1
    echo "fd:$?"
    cat out
    return 3
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"

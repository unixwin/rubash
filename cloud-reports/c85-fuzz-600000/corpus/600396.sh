x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      for j in a b; do
        :
        {
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          case "$x$1" in
            a*)
              (
                set -m
                (
                  printf '%s ' "74:$x:$v"
                  (( n % 2 ))
                  exit "$?"
                ) &
                wait -f "$!"
                echo "wait:$?"
              )
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } >>out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        if (( i == 2 )); then break 2; fi
      done
    done
    return 3
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer a b

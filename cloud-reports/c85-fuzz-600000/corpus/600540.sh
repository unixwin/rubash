x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (( $# == 0 )) && {
      {
        case "$x$i" in
          a|b?)
            for ((i=1;i<=3;i++)); do
              echo "iter:$?:$i"
              (
                set -m
                (
                  (( n+=1 ))
                  printf '%s\0' "8:$x:$v"
                  (( n % 2 ))
                ) &
                wait -f "$!"
                echo "wait:$?"
              )
              if [[ $x = b* ]]; then break; fi
            done
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    return 3
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b

x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      set -m
      (
        set -T
        trap 'echo "RETURN:$?:$x"' RETURN
        set -o pipefail
        {
          case "$x$i" in
            [ab]*)
              (( n+=1 ))
              printf '%s\n' "5:$x:$i:$j"
              (( n % 2 ))
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - RETURN
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
    return 0
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b

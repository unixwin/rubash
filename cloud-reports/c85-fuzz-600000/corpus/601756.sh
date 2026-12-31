x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    case "$x" in
      a*|b*)
        (
          set -m
          (
            trap 'echo "RETURN:$?:$x"' RETURN
            {
              printf '%s\n' "78:$x:$1:$#"
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            trap - RETURN
            exit 3
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner "$x" next && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b

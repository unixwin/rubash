trap 'if [ "$BASH_COMMAND" = "((  ))" ]; then exit 42; fi' DEBUG
((  ))

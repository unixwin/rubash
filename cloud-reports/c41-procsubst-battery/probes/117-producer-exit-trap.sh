cat <(trap 'printf done' EXIT; printf open; exit 27)

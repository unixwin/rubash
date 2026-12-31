printf 'ox\nboar\n' > >({ tr a-z A-Z | paste -sd+; })

// SPDX-License-Identifier: MPL-2.0

// In a module of its own, so that it is done before PDF.js starts to listen.
import { limitPages } from './readerBudget.js';

limitPages(self);
